package dev.aragent.core.routerui

import dev.aragent.core.ui.AragentIcons

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Message
import android.util.Log
import android.view.ViewGroup
import android.webkit.ConsoleMessage
import android.webkit.CookieManager
import android.webkit.JavascriptInterface
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import androidx.activity.compose.BackHandler
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.viewinterop.AndroidView
import androidx.webkit.WebResourceErrorCompat
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewClientCompat
import androidx.webkit.WebViewFeature
import dev.aragent.core.ui.AragentDimensTokens
import dev.aragent.core.ui.AragentPill
import dev.aragent.core.ui.AragentSpacingTokens
import dev.aragent.core.ui.EmptyStateCard
import dev.aragent.core.ui.ErrorBannerCard
import dev.aragent.core.ui.ErrorStateCard
import dev.aragent.core.ui.LocalStatusColors
import dev.aragent.core.ui.StatusDot
import kotlinx.coroutines.delay
import java.io.ByteArrayInputStream
import java.util.concurrent.atomic.AtomicBoolean

@OptIn(ExperimentalLayoutApi::class)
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
    val panelUrl = state.panelUrl?.takeIf {
        RouterUrlGuard.isAllowedPanelUrl(it, state.expectedPort)
    }
    val appDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val statusColors = LocalStatusColors.current
    val spacing = AragentSpacingTokens
    val dimens = AragentDimensTokens

    var webViewRef by remember { mutableStateOf<WebView?>(null) }
    var canGoBack by remember { mutableStateOf(false) }
    var panelFailure by remember(panelUrl) { mutableStateOf<RouterPanelFailure?>(null) }
    var renderEpoch by remember(panelUrl) { mutableIntStateOf(0) }
    var copiedUrl by remember(state.baseUrl) { mutableStateOf(false) }
    var showDetails by rememberSaveable { mutableStateOf(false) }
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current

    LaunchedEffect(panelUrl) { canGoBack = false }
    LaunchedEffect(copiedUrl) {
        if (copiedUrl) {
            delay(COPIED_URL_FEEDBACK_MS)
            copiedUrl = false
        }
    }

    BackHandler(enabled = panelUrl != null && canGoBack) {
        webViewRef?.goBack()
    }

    val statusLabel = stringResource(
        when {
            state.busy -> R.string.router_status_working
            state.running -> R.string.router_status_running
            else -> R.string.router_status_stopped
        },
    )
    val statusDescription = stringResource(R.string.router_status_description, statusLabel)
    val origin = remember(state.baseUrl) {
        state.baseUrl?.let { RouterUrlGuard.host(it) } ?: MANAGED_LOOPBACK_HOST
    }
    val portDescription = stringResource(R.string.router_port_value, state.expectedPort)
    val statusDotColor = when {
        state.busy -> MaterialTheme.colorScheme.tertiary
        state.running -> statusColors.success
        state.error != null -> MaterialTheme.colorScheme.error
        else -> MaterialTheme.colorScheme.outline
    }
    val statusContainer = when {
        state.busy -> MaterialTheme.colorScheme.tertiaryContainer
        state.running -> statusColors.successContainer
        state.error != null -> MaterialTheme.colorScheme.errorContainer
        else -> MaterialTheme.colorScheme.surfaceContainerHighest
    }
    val statusContent = when {
        state.busy -> MaterialTheme.colorScheme.onTertiaryContainer
        state.running -> statusColors.onSuccessContainer
        state.error != null -> MaterialTheme.colorScheme.onErrorContainer
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    val mappedError = state.error?.let { routerErrorMessageRes(it) }
    val routerError = when {
        state.error == null -> null
        mappedError != null -> stringResource(mappedError)
        else -> state.error
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .imePadding()
            .padding(horizontal = spacing.md, vertical = spacing.sm),
        verticalArrangement = Arrangement.spacedBy(spacing.sm),
    ) {
        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
            shape = MaterialTheme.shapes.large,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(horizontal = spacing.md, vertical = spacing.md),
                verticalArrangement = Arrangement.spacedBy(spacing.sm),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(spacing.sm),
                ) {
                    Icon(
                        imageVector = AragentIcons.Outlined.Router,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(spacing.xl),
                    )
                    Text(
                        text = origin,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    Text(
                        text = ":${state.expectedPort}",
                        style = MaterialTheme.typography.titleSmall,
                        fontFamily = FontFamily.Monospace,
                        maxLines = 1,
                        modifier = Modifier.clearAndSetSemantics {
                            contentDescription = portDescription
                        },
                    )
                    AragentPill(
                        text = statusLabel,
                        leading = {
                            StatusDot(color = statusDotColor, description = statusDescription)
                        },
                        container = statusContainer,
                        contentColor = statusContent,
                        modifier = Modifier.semantics { stateDescription = statusDescription },
                    )
                }

                FlowRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(spacing.xs),
                    verticalArrangement = Arrangement.spacedBy(spacing.xs),
                ) {
                    if (state.running) {
                        FilledTonalButton(
                            onClick = onStop,
                            enabled = !state.busy,
                            contentPadding = PaddingValues(
                                horizontal = spacing.lg,
                                vertical = spacing.xs,
                            ),
                            modifier = Modifier.heightIn(min = dimens.touchTarget),
                        ) {
                            Icon(
                                imageVector = AragentIcons.Outlined.Stop,
                                contentDescription = null,
                                modifier = Modifier.size(spacing.lg),
                            )
                            Spacer(Modifier.width(spacing.xs))
                            Text(stringResource(R.string.router_action_stop), maxLines = 1)
                        }
                    } else {
                        Button(
                            onClick = onStart,
                            enabled = !state.busy,
                            contentPadding = PaddingValues(
                                horizontal = spacing.lg,
                                vertical = spacing.xs,
                            ),
                            modifier = Modifier.heightIn(min = dimens.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.PlayArrow,
                                contentDescription = null,
                                modifier = Modifier.size(spacing.lg),
                            )
                            Spacer(Modifier.width(spacing.xs))
                            Text(stringResource(R.string.router_action_start), maxLines = 1)
                        }
                    }
                    if (panelUrl != null) {
                        IconButton(
                            onClick = { openInBrowser(context, panelUrl) },
                            modifier = Modifier.size(dimens.touchTarget),
                        ) {
                            Icon(
                                imageVector = AragentIcons.Outlined.OpenInBrowser,
                                contentDescription = stringResource(R.string.router_action_open_in_browser),
                                modifier = Modifier.size(spacing.xl),
                            )
                        }
                    }
                    if (panelUrl != null && canGoBack) {
                        IconButton(
                            onClick = { webViewRef?.goBack() },
                            modifier = Modifier.size(dimens.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                                contentDescription = stringResource(R.string.router_action_panel_back),
                                modifier = Modifier.size(spacing.xl),
                            )
                        }
                    }
                    IconButton(
                        onClick = { showDetails = !showDetails },
                        modifier = Modifier.size(dimens.touchTarget),
                    ) {
                        Icon(
                            imageVector = if (showDetails) {
                                AragentIcons.Outlined.ExpandLess
                            } else {
                                AragentIcons.Outlined.ExpandMore
                            },
                            contentDescription = stringResource(
                                if (showDetails) {
                                    R.string.router_action_hide_details
                                } else {
                                    R.string.router_action_show_details
                                },
                            ),
                            modifier = Modifier.size(spacing.xl),
                        )
                    }
                    if (panelUrl != null && panelFailure == null) {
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
                            modifier = Modifier.size(dimens.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Refresh,
                                contentDescription = stringResource(R.string.router_action_reload_panel),
                                modifier = Modifier.size(spacing.xl),
                            )
                        }
                    } else if (panelUrl == null) {
                        IconButton(
                            onClick = onRefresh,
                            modifier = Modifier.size(dimens.touchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Refresh,
                                contentDescription = stringResource(R.string.router_action_refresh_status),
                                modifier = Modifier.size(spacing.xl),
                            )
                        }
                    }
                }

                AnimatedVisibility(visible = showDetails) {
                    Column(verticalArrangement = Arrangement.spacedBy(spacing.sm)) {
                        state.baseUrl?.let { url ->
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(spacing.sm),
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
                                    modifier = Modifier.size(dimens.touchTarget),
                                ) {
                                    Icon(
                                        imageVector = AragentIcons.Outlined.ContentCopy,
                                        contentDescription = stringResource(
                                            if (copiedUrl) {
                                                R.string.router_action_copied_url
                                            } else {
                                                R.string.router_action_copy_url
                                            },
                                        ),
                                        modifier = Modifier.size(spacing.lg),
                                    )
                                }
                            }
                        }

                        if (state.callbackPorts.isNotEmpty()) {
                            FlowRow(
                                horizontalArrangement = Arrangement.spacedBy(spacing.xs),
                                verticalArrangement = Arrangement.spacedBy(spacing.xs),
                            ) {
                                state.callbackPorts.forEach { cb ->
                                    val callbackDotColor = when {
                                        cb.error != null -> MaterialTheme.colorScheme.error
                                        cb.bound -> statusColors.success
                                        else -> MaterialTheme.colorScheme.error
                                    }
                                    val callbackContainer = when {
                                        cb.error != null -> MaterialTheme.colorScheme.errorContainer
                                        cb.bound -> statusColors.successContainer
                                        else -> MaterialTheme.colorScheme.surfaceContainerHighest
                                    }
                                    val callbackContent = when {
                                        cb.error != null -> MaterialTheme.colorScheme.onErrorContainer
                                        cb.bound -> statusColors.onSuccessContainer
                                        else -> MaterialTheme.colorScheme.onSurfaceVariant
                                    }
                                    val callbackDescription = stringResource(
                                        when {
                                            cb.error != null -> R.string.router_callback_error
                                            cb.bound -> R.string.router_callback_bound
                                            else -> R.string.router_callback_unbound
                                        },
                                        cb.provider,
                                        cb.port,
                                    )
                                    AragentPill(
                                        text = stringResource(
                                            R.string.router_callback_port,
                                            cb.provider,
                                            cb.port,
                                        ),
                                        leading = {
                                            StatusDot(color = callbackDotColor)
                                        },
                                        container = callbackContainer,
                                        contentColor = callbackContent,
                                        modifier = Modifier.clearAndSetSemantics {
                                            contentDescription = callbackDescription
                                        },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }

        if (routerError != null) {
            ErrorBannerCard(
                errorText = routerError,
                onDismiss = onDismissError,
                actionLabel = stringResource(R.string.router_action_retry),
                onAction = if (state.running) onRefresh else onStart,
            )
        }

        when {
            panelUrl != null -> {
                val activePanelUrl = panelUrl
                val failure = panelFailure
                if (failure != null) {
                    val (failureTitle, failureMessage) = when (failure) {
                        RouterPanelFailure.RendererCrash ->
                            stringResource(R.string.router_panel_crashed_title) to
                                stringResource(R.string.router_panel_crashed_message)
                        RouterPanelFailure.LoadFailed ->
                            stringResource(R.string.router_panel_load_failed_title) to
                                stringResource(R.string.router_panel_load_failed_message)
                        is RouterPanelFailure.HttpError ->
                            stringResource(R.string.router_panel_http_failed_title) to
                                stringResource(
                                    R.string.router_panel_http_failed_message,
                                    failure.statusCode,
                                )
                    }
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth()
                            .padding(spacing.lg),
                        contentAlignment = Alignment.Center,
                    ) {
                        ErrorStateCard(
                            title = failureTitle,
                            message = failureMessage,
                            actionLabel = stringResource(R.string.router_action_retry),
                            onAction = {
                                panelFailure = null
                                renderEpoch += 1
                            },
                        )
                    }
                } else {
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceContainerLow,
                        shape = MaterialTheme.shapes.large,
                        modifier = Modifier.weight(1f).fillMaxWidth(),
                    ) {
                        key(renderEpoch) {
                            RouterPanelBody(
                                panelUrl = activePanelUrl,
                                expectedPort = state.expectedPort,
                                managementKey = managementKey,
                                appDark = appDark,
                                onWebViewCreated = { webViewRef = it },
                                onCanGoBackChange = { canGoBack = it },
                                onFailure = { failure ->
                                    panelFailure = failure
                                    webViewRef = null
                                    canGoBack = false
                                },
                                modifier = Modifier.fillMaxSize(),
                            )
                        }
                    }
                }
            }
            state.running || state.panelUrl != null -> {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .padding(spacing.lg),
                    contentAlignment = Alignment.Center,
                ) {
                    ErrorStateCard(
                        title = stringResource(R.string.router_panel_url_rejected_title),
                        message = stringResource(R.string.router_panel_url_rejected_message),
                        actionLabel = stringResource(R.string.router_action_retry),
                        onAction = onRefresh,
                    )
                }
            }
            else -> {
                Box(
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                    contentAlignment = Alignment.Center,
                ) {
                    EmptyStateCard(
                        icon = AragentIcons.Outlined.Router,
                        title = stringResource(R.string.router_empty_title),
                        subtitle = stringResource(R.string.router_empty_subtitle),
                        actionLabel = stringResource(R.string.router_action_start_router),
                        onAction = onStart,
                    )
                }
            }
        }
    }
}

private sealed interface RouterPanelFailure {
    data object RendererCrash : RouterPanelFailure
    data object LoadFailed : RouterPanelFailure
    data class HttpError(val statusCode: Int) : RouterPanelFailure
}

@Composable
private fun RouterPanelBody(
    panelUrl: String,
    expectedPort: Int,
    managementKey: String,
    appDark: Boolean,
    onWebViewCreated: (WebView?) -> Unit,
    onCanGoBackChange: (Boolean) -> Unit,
    onFailure: (RouterPanelFailure) -> Unit,
    modifier: Modifier = Modifier,
) {
    var progress by remember { mutableIntStateOf(0) }
    val showProgress by remember { derivedStateOf { progress in 1..99 } }

    Box(modifier = modifier.fillMaxSize()) {
        RouterPanelWebView(
            panelUrl = panelUrl,
            expectedPort = expectedPort,
            managementKey = managementKey,
            appDark = appDark,
            onProgress = { progress = it },
            onStarted = { progress = 0 },
            onCanGoBackChange = onCanGoBackChange,
            onWebViewCreated = onWebViewCreated,
            onFailure = onFailure,
            modifier = Modifier.fillMaxSize(),
        )
        if (showProgress) {
            LinearProgressIndicator(
                progress = { progress / 100f },
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .fillMaxWidth(),
            )
        }
    }
}

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun RouterPanelWebView(
    panelUrl: String,
    expectedPort: Int,
    managementKey: String,
    appDark: Boolean,
    onProgress: (Int) -> Unit,
    onStarted: () -> Unit,
    onCanGoBackChange: (Boolean) -> Unit,
    onWebViewCreated: (WebView?) -> Unit,
    onFailure: (RouterPanelFailure) -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val background = MaterialTheme.colorScheme.surface
    var webView by remember { mutableStateOf<WebView?>(null) }
    var loadedPanelUrl by remember { mutableStateOf<String?>(null) }
    var pageLoaded by remember { mutableStateOf(false) }

    LaunchedEffect(appDark, pageLoaded) {
        val view = webView
        if (view != null && pageLoaded) {
            view.evaluateJavascript(panelThemeAlignmentJs(appDark), null)
        }
    }

    DisposableEffect(Unit) {
        onDispose {
            onWebViewCreated(null)
            onCanGoBackChange(false)
            webView?.apply {
                removeJavascriptInterface(PANEL_BRIDGE_NAME)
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
            val panelBridge = AragentPanelBridge(
                viewProvider = { webView },
                expectedPort = expectedPort,
                onOpenExternal = { externalUrl -> openInBrowser(context, externalUrl) },
            )
            var bridgeAttached = false
            WebView(ctx).apply {
                layoutParams = ViewGroup.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT,
                )
                settings.configurePanelWebView()
                setBackgroundColor(background.toArgb())
                settings.setSupportMultipleWindows(true)
                settings.javaScriptCanOpenWindowsAutomatically = true
                CookieManager.getInstance().setAcceptCookie(true)
                addJavascriptInterface(panelBridge, PANEL_BRIDGE_NAME)
                bridgeAttached = true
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
                            settings.configurePanelWebView()
                            setBackgroundColor(background.toArgb())
                            webViewClient = object : WebViewClientCompat() {
                                private fun routeTarget(popupView: WebView, target: String) {
                                    if (!handled.compareAndSet(false, true)) return
                                    when {
                                        RouterUrlGuard.isExternalHttps(target) -> {
                                            RouterScreenLog.i(
                                                RouterScreenLog.TAG_WEB,
                                                "WebView window.open -> browser ${RouterScreenLog.redactUrl(target)}",
                                            )
                                            openInBrowser(context, target)
                                        }
                                        RouterUrlGuard.isLocalManagementNavigation(target, expectedPort) -> {
                                            hostView.loadUrl(target)
                                        }
                                        else -> {
                                            RouterScreenLog.w(
                                                RouterScreenLog.TAG_WEB,
                                                "Blocked WebView popup navigation to ${RouterScreenLog.redactUrl(target)}",
                                            )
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

                                override fun shouldInterceptRequest(
                                    popupView: WebView,
                                    request: WebResourceRequest,
                                ): WebResourceResponse? {
                                    val url = request.url?.toString().orEmpty()
                                    if (RouterUrlGuard.isAllowedSubresourceUrl(url, expectedPort)) return null
                                    RouterScreenLog.w(
                                        RouterScreenLog.TAG_WEB,
                                        "Blocked WebView popup subresource ${RouterScreenLog.redactUrl(url)}",
                                    )
                                    return blockedSubresourceResponse()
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
                            val source = RouterLogSanitizer.redactUrl(consoleMessage.sourceId() ?: "")
                            val text = RouterLogSanitizer.redactMessage(consoleMessage.message() ?: "")
                            RouterScreenLog.w(
                                RouterScreenLog.TAG_WEB,
                                "WebView console [$level] $source:${consoleMessage.lineNumber()}: $text",
                            )
                        }
                        return super.onConsoleMessage(consoleMessage)
                    }
                }
                webViewClient = object : WebViewClientCompat() {
                    override fun onPageStarted(
                        view: WebView,
                        url: String?,
                        favicon: android.graphics.Bitmap?,
                    ) {
                        super.onPageStarted(view, url, favicon)
                        if (url != null && url != "about:blank") {
                            val localDocument = RouterUrlGuard.isLocalManagementNavigation(url, expectedPort)
                            if (localDocument && !bridgeAttached) {
                                view.addJavascriptInterface(panelBridge, PANEL_BRIDGE_NAME)
                                bridgeAttached = true
                            } else if (!localDocument && bridgeAttached) {
                                view.removeJavascriptInterface(PANEL_BRIDGE_NAME)
                                bridgeAttached = false
                            }
                        }
                        pageLoaded = false
                        onStarted()
                    }

                    override fun shouldInterceptRequest(
                        view: WebView,
                        request: WebResourceRequest,
                    ): WebResourceResponse? {
                        val url = request.url?.toString().orEmpty()
                        if (RouterUrlGuard.isAllowedSubresourceUrl(url, expectedPort)) return null
                        RouterScreenLog.w(
                            RouterScreenLog.TAG_WEB,
                            "Blocked WebView subresource ${RouterScreenLog.redactUrl(url)}",
                        )
                        return blockedSubresourceResponse()
                    }

                    override fun onReceivedError(
                        view: WebView,
                        request: WebResourceRequest,
                        error: WebResourceErrorCompat,
                    ) {
                        val url = RouterScreenLog.redactUrl(request.url?.toString().orEmpty())
                        val description = RouterScreenLog.redactMessage(error.description?.toString().orEmpty())
                        RouterScreenLog.w(
                            RouterScreenLog.TAG_WEB,
                            "WebView error main=${request.isForMainFrame} url=$url code=${error.errorCode} desc=$description",
                        )
                        if (request.isForMainFrame && !error.isNavigationAbort()) {
                            onFailure(RouterPanelFailure.LoadFailed)
                        }
                    }

                    override fun onReceivedHttpError(
                        view: WebView,
                        request: WebResourceRequest,
                        errorResponse: WebResourceResponse,
                    ) {
                        val url = RouterScreenLog.redactUrl(request.url?.toString().orEmpty())
                        RouterScreenLog.w(
                            RouterScreenLog.TAG_WEB,
                            "WebView HTTP ${errorResponse.statusCode} main=${request.isForMainFrame} url=$url",
                        )
                        if (request.isForMainFrame) {
                            onFailure(RouterPanelFailure.HttpError(errorResponse.statusCode))
                        }
                    }

                    override fun onRenderProcessGone(
                        view: WebView,
                        detail: RenderProcessGoneDetail,
                    ): Boolean {
                        RouterScreenLog.e(
                            RouterScreenLog.TAG_WEB,
                            "WebView render process gone didCrash=${detail.didCrash()} priority=${detail.rendererPriorityAtExit()}; showing panel error",
                        )
                        onWebViewCreated(null)
                        (view.parent as? android.view.ViewGroup)?.removeView(view)
                        runCatching { view.destroy() }
                        webView = null
                        loadedPanelUrl = null
                        pageLoaded = false
                        onFailure(RouterPanelFailure.RendererCrash)
                        return true
                    }

                    override fun doUpdateVisitedHistory(view: WebView, url: String?, isReload: Boolean) {
                        super.doUpdateVisitedHistory(view, url, isReload)
                        onCanGoBackChange(view.canGoBack())
                    }

                    override fun onPageFinished(view: WebView, url: String?) {
                        CookieManager.getInstance().flush()
                        onCanGoBackChange(view.canGoBack())
                        val current = view.url ?: return
                        if (!RouterUrlGuard.isLocalManagementNavigation(current, expectedPort)) return
                        pageLoaded = true
                        view.evaluateJavascript(AUTO_SUBMIT_PANEL_JS, null)
                        view.evaluateJavascript(PANEL_MOBILE_PATCH_JS, null)
                    }
                    override fun shouldOverrideUrlLoading(
                        view: WebView,
                        request: WebResourceRequest,
                    ): Boolean {
                        if (!request.isForMainFrame) return false
                        val url = request.url.toString()
                        if (RouterUrlGuard.isLocalManagementNavigation(url, expectedPort)) return false
                        if (RouterUrlGuard.isExternalHttps(url)) {
                            RouterScreenLog.i(
                                RouterScreenLog.TAG_WEB,
                                "WebView external OAuth -> browser ${RouterScreenLog.redactUrl(url)}",
                            )
                            openInBrowser(context, url)
                            return true
                        }
                        RouterScreenLog.w(
                            RouterScreenLog.TAG_WEB,
                            "Blocked WebView navigation to ${RouterScreenLog.redactUrl(url)}",
                        )
                        return true
                    }
                }
                if (RouterUrlGuard.isAllowedPanelUrl(panelUrl, expectedPort)) {
                    RouterScreenLog.i(
                        RouterScreenLog.TAG_WEB,
                        "WebView loadUrl ${RouterScreenLog.redactUrl(panelUrl)}",
                    )
                    loadedPanelUrl = panelUrl
                    loadUrl(panelUrl, panelAuthHeaders(managementKey))
                } else {
                    RouterScreenLog.w(
                        RouterScreenLog.TAG_WEB,
                        "Blocked initial WebView panel URL ${RouterScreenLog.redactUrl(panelUrl)}",
                    )
                }
                webView = this
                onWebViewCreated(this)
            }
        },
        update = { view ->
            view.setBackgroundColor(background.toArgb())
            if (loadedPanelUrl != panelUrl && RouterUrlGuard.isAllowedPanelUrl(panelUrl, expectedPort)) {
                RouterScreenLog.i(
                    RouterScreenLog.TAG_WEB,
                    "WebView panelUrl changed -> loadUrl ${RouterScreenLog.redactUrl(panelUrl)}",
                )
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

private fun routerErrorMessageRes(message: String): Int? = when (message) {
    RouterErrorCodes.UNAVAILABLE -> R.string.router_error_unavailable
    RouterErrorCodes.CONFIG_UNAVAILABLE -> R.string.router_error_config_unavailable
    RouterErrorCodes.START_FAILED -> R.string.router_error_start_failed
    RouterErrorCodes.STOP_FAILED -> R.string.router_error_stop_failed
    RouterErrorCodes.NOT_READY -> R.string.router_error_not_ready
    else -> null
}

@SuppressLint("SetJavaScriptEnabled")
@Suppress("DEPRECATION")
private fun WebSettings.configurePanelWebView() {
    javaScriptEnabled = true
    domStorageEnabled = true
    allowFileAccess = false
    allowContentAccess = false
    mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        forceDark = WebSettings.FORCE_DARK_OFF
    }
    if (WebViewFeature.isFeatureSupported(WebViewFeature.ALGORITHMIC_DARKENING)) {
        runCatching { WebSettingsCompat.setAlgorithmicDarkeningAllowed(this, false) }
    }
}

private fun WebResourceErrorCompat.isNavigationAbort(): Boolean =
    description?.toString()?.contains("ERR_ABORTED", ignoreCase = true) == true

/**
 * Aligns only the panel's automatic theme with the app theme. A persisted
 * explicit choice (`dark`, `white`, or `light`) always wins, and any storage or
 * API failure degrades to a no-op.
 */
private fun panelThemeAlignmentJs(appDark: Boolean): String {
    val themeValue = if (appDark) "'dark'" else "'white'"
    return """
        (function() {
          try {
            var stored = localStorage.getItem('cli-proxy-theme');
            var storedTheme = null;
            if (stored) {
              var parsed = JSON.parse(stored);
              storedTheme = parsed && parsed.state ? parsed.state.theme : null;
            }
            if (storedTheme === 'dark' || storedTheme === 'white' || storedTheme === 'light') return;

            function applyTheme() {
              try {
                document.documentElement.setAttribute('data-theme', $themeValue);
              } catch (error) {}
            }

            applyTheme();
            setTimeout(applyTheme, 250);
          } catch (error) {}
        })();
    """.trimIndent()
}

private const val MANAGED_LOOPBACK_HOST = "127.0.0.1"
private const val COPIED_URL_FEEDBACK_MS = 2_000L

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

private const val PANEL_BRIDGE_NAME = "AragentPanelBridge"

private class AragentPanelBridge(
    private val viewProvider: () -> WebView?,
    private val expectedPort: Int,
    private val onOpenExternal: (String) -> Unit,
) {
    @JavascriptInterface
    fun openExternal(url: String) {
        val view = viewProvider() ?: return
        view.post {
            val current = view.url
            if (current != null &&
                RouterUrlGuard.isExpectedOrigin(current, expectedPort) &&
                RouterUrlGuard.isLocalManagementNavigation(current, expectedPort) &&
                RouterUrlGuard.isExternalHttps(url)
            ) {
                RouterScreenLog.i(
                    RouterScreenLog.TAG_WEB,
                    "WebView bridge window.open -> browser ${RouterScreenLog.redactUrl(url)}",
                )
                onOpenExternal(url)
            } else {
                RouterScreenLog.w(
                    RouterScreenLog.TAG_WEB,
                    "Blocked WebView bridge openExternal url=${RouterScreenLog.redactUrl(url)} " +
                        "from=${RouterScreenLog.redactUrl(current ?: "")}",
                )
            }
        }
    }
}

private const val PANEL_MOBILE_PATCH_JS = """
(function() {
  if (!document.getElementById('aragent-mobile-fix')) {
    var style = document.createElement('style');
    style.id = 'aragent-mobile-fix';
    style.textContent = [
      'html, body, #root { min-height: 100% !important; }',
      '.content.content-logs { min-height: 0 !important; height: 100vh !important; height: 100dvh !important; overflow: auto !important; }',
      '.main-content.main-content-logs { min-height: 0 !important; height: 100% !important; overflow: auto !important; }',
      '[class*="LogsPage-module__logPanel___"] { min-height: 220px !important; }',
      '.page-transition, .page-transition__layer { min-height: 100%; opacity: 1 !important; transform: none !important; }',
      '[data-reveal] { opacity: 1 !important; transform: none !important; }',
      '.modal { max-width: 96vw !important; max-height: 88vh !important; max-height: min(88dvh, calc(100dvh - 16px)) !important; }',
      '.modal-body { overflow-y: auto !important; max-height: 68vh !important; max-height: min(68dvh, calc(100dvh - 112px)) !important; -webkit-overflow-scrolling: touch; }'
    ].join('\n');
    (document.head || document.documentElement).appendChild(style);
  }
  if (!window.__aragentOpenPatched) {
    window.__aragentOpenPatched = true;
    var origOpen = window.open;
    window.open = function(url) {
      if (typeof url === 'string' && /^https:\/\//i.test(url) && window.AragentPanelBridge) {
        window.AragentPanelBridge.openExternal(url);
        return { closed: false, focus: function(){}, close: function(){} };
      }
      return origOpen ? origOpen.apply(window, arguments) : null;
    };
  }
})();
"""

private fun openInBrowser(context: Context, url: String) {
    runCatching {
        CustomTabsIntent.Builder().build().launchUrl(context, Uri.parse(url))
    }.onFailure {
        runCatching {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        }.onFailure { fallbackError ->
            RouterScreenLog.w(
                RouterScreenLog.TAG_WEB,
                "No browser available for ${RouterScreenLog.redactUrl(url)}",
                fallbackError,
            )
        }
    }
}

private fun blockedSubresourceResponse(): WebResourceResponse =
    WebResourceResponse(
        "text/plain",
        "utf-8",
        403,
        "Forbidden",
        emptyMap<String, String>(),
        ByteArrayInputStream(ByteArray(0)),
    )

private object RouterScreenLog {
    const val TAG_WEB = "AragentWeb"

    fun redactUrl(url: String): String = RouterLogSanitizer.redactUrl(url)

    fun redactMessage(message: String): String = RouterLogSanitizer.redactMessage(message)

    fun i(tag: String, message: String) {
        Log.i(tag, RouterLogSanitizer.redactMessage(message))
    }

    fun w(tag: String, message: String, throwable: Throwable? = null) {
        Log.w(tag, RouterLogSanitizer.formatMessage(message, throwable))
    }

    fun e(tag: String, message: String, throwable: Throwable? = null) {
        Log.e(tag, RouterLogSanitizer.formatMessage(message, throwable))
    }
}
