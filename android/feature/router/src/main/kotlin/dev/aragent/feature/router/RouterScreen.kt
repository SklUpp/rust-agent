package dev.aragent.feature.router

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Message
import android.webkit.ConsoleMessage
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.OpenInBrowser
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Router
import androidx.compose.material.icons.outlined.Stop
import androidx.compose.material3.Button
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.webkit.WebResourceErrorCompat
import androidx.webkit.WebViewClientCompat
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.ui.EmptyStateCard
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.StatusPill
import dev.aragent.core.ui.StatusTone
import java.util.concurrent.atomic.AtomicBoolean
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
    val panelUrl = state.baseUrl?.takeIf { state.running }?.let { "$it/management.html" }
    var webViewRef by remember { mutableStateOf<WebView?>(null) }
    var pageProgress by remember { mutableIntStateOf(0) }
    var renderEpoch by remember { mutableIntStateOf(0) }
    var copiedUrl by remember(state.baseUrl) { mutableStateOf(false) }
    val clipboard = LocalClipboardManager.current

    Column(
        modifier = modifier
            .fillMaxSize()
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
            shape = MaterialTheme.shapes.large,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Router,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(20.dp),
                        )
                        Text("Local Router", style = MaterialTheme.typography.titleMedium)
                    }
                    StatusPill(
                        label = when {
                            state.busy -> "Working"
                            state.running -> "Running"
                            else -> "Stopped"
                        },
                        tone = when {
                            state.busy -> StatusTone.Warning
                            state.running -> StatusTone.Success
                            else -> StatusTone.Neutral
                        },
                        loading = state.busy,
                    )
                }

                state.baseUrl?.let { url ->
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = url,
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(
                            onClick = {
                                clipboard.setText(AnnotatedString(url))
                                copiedUrl = true
                            },
                            modifier = Modifier.size(28.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.ContentCopy,
                                contentDescription = if (copiedUrl) "Copied URL" else "Copy URL",
                                modifier = Modifier.size(15.dp),
                            )
                        }
                    }
                }

                if (state.callbackPorts.isNotBlank()) {
                    Text(
                        text = "OAuth callbacks: ${state.callbackPorts}",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (state.running) {
                        FilledTonalButton(onClick = onStop, enabled = !state.busy) {
                            Icon(Icons.Outlined.Stop, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(4.dp))
                            Text("Stop")
                        }
                    } else {
                        Button(onClick = onStart, enabled = !state.busy) {
                            Icon(Icons.Outlined.PlayArrow, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(4.dp))
                            Text("Start")
                        }
                    }
                    if (panelUrl != null) {
                        OutlinedButton(onClick = { openInBrowser(context, panelUrl) }) {
                            Icon(Icons.Outlined.OpenInBrowser, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(4.dp))
                            Text("Browser")
                        }
                    }
                    Spacer(Modifier.weight(1f))
                    if (panelUrl != null) {
                        IconButton(
                            onClick = {
                                webViewRef?.let { view ->
                                    val current = view.url
                                    if (current != null &&
                                        RouterUrlGuard.isLocalManagementNavigation(current, state.expectedPort)
                                    ) {
                                        view.reload()
                                    } else if (RouterUrlGuard.isAllowedPanelUrl(panelUrl, state.expectedPort)) {
                                        view.loadUrl(panelUrl, panelAuthHeaders(managementKey))
                                    }
                                }
                            },
                        ) {
                            Icon(Icons.Outlined.Refresh, contentDescription = "Reload panel")
                        }
                    } else {
                        IconButton(onClick = onRefresh) {
                            Icon(Icons.Outlined.Refresh, contentDescription = "Refresh status")
                        }
                    }
                }
            }
        }

        state.error?.let { message ->
            ErrorBannerCard(
                errorText = message,
                onDismiss = onDismissError,
                actionLabel = "Retry",
                onAction = onStart,
            )
        }

        if (panelUrl != null) {
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerLow,
                shape = MaterialTheme.shapes.large,
                modifier = Modifier.weight(1f).fillMaxWidth(),
            ) {
                Column(modifier = Modifier.fillMaxSize()) {
                    if (pageProgress in 1..99) {
                        LinearProgressIndicator(
                            progress = { pageProgress / 100f },
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                    key(renderEpoch) {
                        RouterPanelWebView(
                            panelUrl = panelUrl,
                            expectedPort = state.expectedPort,
                            managementKey = managementKey,
                            onProgress = { pageProgress = it },
                            onWebViewCreated = { webViewRef = it },
                            onRendererCrash = { renderEpoch += 1 },
                            modifier = Modifier.weight(1f).fillMaxWidth(),
                        )
                    }
                }
            }
        } else {
            Box(
                modifier = Modifier.weight(1f).fillMaxWidth(),
                contentAlignment = Alignment.Center,
            ) {
                EmptyStateCard(
                    icon = Icons.Outlined.Router,
                    title = "Router is stopped",
                    subtitle = "Start the local router to manage OAuth accounts, API keys, and model routing.",
                    actionLabel = "Start router",
                    onAction = onStart,
                )
            }
        }
    }
}

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun RouterPanelWebView(
    panelUrl: String,
    expectedPort: Int,
    managementKey: String,
    onProgress: (Int) -> Unit,
    onWebViewCreated: (WebView?) -> Unit,
    onRendererCrash: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    var webView by remember { mutableStateOf<WebView?>(null) }
    var loadedPanelUrl by remember { mutableStateOf<String?>(null) }

    DisposableEffect(Unit) {
        onDispose {
            onWebViewCreated(null)
            webView?.apply {
                stopLoading()
                loadUrl("about:blank")
                destroy()
            }
            webView = null
        }
    }

    AndroidView(
        modifier = modifier,
        factory = { ctx ->
            WebView(ctx).apply {
                settings.javaScriptEnabled = true
                settings.domStorageEnabled = true
                settings.allowFileAccess = false
                settings.allowContentAccess = false
                settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
                settings.setSupportMultipleWindows(true)
                settings.javaScriptCanOpenWindowsAutomatically = true
                CookieManager.getInstance().setAcceptCookie(true)
                webChromeClient = object : WebChromeClient() {
                    override fun onProgressChanged(view: WebView?, newProgress: Int) {
                        onProgress(newProgress)
                    }

                    override fun onCreateWindow(
                        view: WebView?,
                        isDialog: Boolean,
                        isUserGesture: Boolean,
                        resultMsg: Message?,
                    ): Boolean {
                        val hostView = view ?: return false
                        val transport = resultMsg?.obj as? WebView.WebViewTransport ?: return false
                        val handled = AtomicBoolean(false)
                        val popup = WebView(hostView.context).apply {
                            settings.javaScriptEnabled = true
                            webViewClient = object : WebViewClientCompat() {
                                private fun routeTarget(popupView: WebView, target: String) {
                                    if (!handled.compareAndSet(false, true)) return
                                    when {
                                        RouterUrlGuard.isExternalHttps(target) -> {
                                            AragentLog.i(AragentLog.TAG_WEB, "WebView window.open -> browser $target")
                                            openInBrowser(context, target)
                                        }
                                        RouterUrlGuard.isLocalManagementNavigation(target, expectedPort) -> {
                                            hostView.loadUrl(target)
                                        }
                                        else -> {
                                            AragentLog.w(AragentLog.TAG_WEB, "Blocked WebView popup navigation to $target")
                                        }
                                    }
                                    popupView.post {
                                        popupView.stopLoading()
                                        popupView.destroy()
                                    }
                                }

                                override fun shouldOverrideUrlLoading(
                                    popupView: WebView,
                                    request: WebResourceRequest,
                                ): Boolean {
                                    routeTarget(popupView, request.url.toString())
                                    return true
                                }

                                override fun onPageStarted(
                                    popupView: WebView,
                                    url: String?,
                                    favicon: android.graphics.Bitmap?,
                                ) {
                                    if (!url.isNullOrBlank() && url != "about:blank") {
                                        routeTarget(popupView, url)
                                    }
                                }
                            }
                        }
                        transport.webView = popup
                        resultMsg.sendToTarget()
                        return true
                    }

                    override fun onConsoleMessage(consoleMessage: ConsoleMessage): Boolean {
                        val level = consoleMessage.messageLevel()
                        if (level == ConsoleMessage.MessageLevel.ERROR || level == ConsoleMessage.MessageLevel.WARNING) {
                            AragentLog.w(
                                AragentLog.TAG_WEB,
                                "WebView console [$level] ${consoleMessage.sourceId()}:${consoleMessage.lineNumber()}: ${consoleMessage.message()}",
                            )
                        }
                        return super.onConsoleMessage(consoleMessage)
                    }
                }
                webViewClient = object : WebViewClientCompat() {
                    override fun onReceivedError(
                        view: WebView,
                        request: WebResourceRequest,
                        error: WebResourceErrorCompat,
                    ) {
                        AragentLog.w(
                            AragentLog.TAG_WEB,
                            "WebView error main=${request.isForMainFrame} url=${request.url} code=${error.errorCode} desc=${error.description}",
                        )
                    }

                    override fun onReceivedHttpError(
                        view: WebView,
                        request: WebResourceRequest,
                        errorResponse: WebResourceResponse,
                    ) {
                        AragentLog.w(
                            AragentLog.TAG_WEB,
                            "WebView HTTP ${errorResponse.statusCode} main=${request.isForMainFrame} url=${request.url}",
                        )
                    }

                    override fun onRenderProcessGone(
                        view: WebView,
                        detail: RenderProcessGoneDetail,
                    ): Boolean {
                        AragentLog.e(
                            AragentLog.TAG_WEB,
                            "WebView render process gone didCrash=${detail.didCrash()} priority=${detail.rendererPriorityAtExit()}; recreating WebView",
                        )
                        onWebViewCreated(null)
                        (view.parent as? android.view.ViewGroup)?.removeView(view)
                        runCatching { view.destroy() }
                        webView = null
                        loadedPanelUrl = null
                        onRendererCrash()
                        return true
                    }

                    override fun onPageFinished(view: WebView, url: String?) {
                        CookieManager.getInstance().flush()
                        val current = view.url ?: return
                        if (!RouterUrlGuard.isLocalManagementNavigation(current, expectedPort)) return
                        view.evaluateJavascript(AUTO_SUBMIT_PANEL_JS, null)
                    }

                    override fun shouldOverrideUrlLoading(
                        view: WebView,
                        request: WebResourceRequest,
                    ): Boolean {
                        if (!request.isForMainFrame) return false
                        val url = request.url.toString()
                        if (RouterUrlGuard.isLocalManagementNavigation(url, expectedPort)) return false
                        if (RouterUrlGuard.isExternalHttps(url)) {
                            AragentLog.i(AragentLog.TAG_WEB, "WebView external OAuth -> browser $url")
                            openInBrowser(context, url)
                            return true
                        }
                        AragentLog.w(AragentLog.TAG_WEB, "Blocked WebView navigation to $url")
                        return true
                    }
                }
                if (RouterUrlGuard.isAllowedPanelUrl(panelUrl, expectedPort)) {
                    AragentLog.i(AragentLog.TAG_WEB, "WebView loadUrl $panelUrl")
                    loadedPanelUrl = panelUrl
                    loadUrl(panelUrl, panelAuthHeaders(managementKey))
                } else {
                    AragentLog.w(AragentLog.TAG_WEB, "Blocked initial WebView panel URL $panelUrl")
                }
                webView = this
                onWebViewCreated(this)
            }
        },
        update = { view ->
            if (loadedPanelUrl != panelUrl && RouterUrlGuard.isAllowedPanelUrl(panelUrl, expectedPort)) {
                AragentLog.i(AragentLog.TAG_WEB, "WebView panelUrl changed -> loadUrl $panelUrl")
                loadedPanelUrl = panelUrl
                view.loadUrl(panelUrl, panelAuthHeaders(managementKey))
            }
        },
    )
}

private fun panelAuthHeaders(managementKey: String): Map<String, String> = mapOf(
    "Authorization" to "Bearer $managementKey",
    "X-Management-Key" to managementKey,
)

// Submits the management panel's key prompt with a non-secret placeholder; the
// local router swaps the HttpOnly session cookie back to the real key in
// panelSessionMiddleware so the secret never touches WebView JS or localStorage.
private const val AUTO_SUBMIT_PANEL_JS = """
(function() {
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
    var form = input.closest('form');
    if (form) {
      form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    }
  }
  unlock();
})();
"""

private fun openInBrowser(context: Context, url: String) {
    runCatching {
        CustomTabsIntent.Builder().build().launchUrl(context, Uri.parse(url))
    }.onFailure {
        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
    }
}
