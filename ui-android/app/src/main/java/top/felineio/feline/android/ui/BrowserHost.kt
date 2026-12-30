package top.felineio.feline.android.ui

import android.annotation.SuppressLint
import android.annotation.TargetApi
import android.app.Activity
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Rect
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Base64
import android.view.PixelCopy
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.io.ByteArrayOutputStream
import java.net.URLEncoder
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import org.json.JSONObject
import org.json.JSONTokener
import uniffi.feline_ffi.BrowserCallback

/**
 * The app's own browser, driven by the model's `browser` tool.
 *
 * Only one page is kept: the WebView lives while the app does, so its cookies and storage are the
 * model's browsing memory, and a check solved once is not asked again. The sheet that shows the
 * page stays hidden until a human check is on screen; then the reader solves it and the waiting
 * tool call resumes on its own.
 */
internal class BrowserHost(private val context: Context) : BrowserCallback {

    /** Whether the page is on screen. Written only on the main thread. */
    var sheetVisible by mutableStateOf(false)
        private set

    /** The address the page is showing, for the sheet's header. Main thread only. */
    var pageAddress by mutableStateOf("")
        private set

    /**
     * Whether a page has been built. The sheet keeps it in the view tree once it exists, even while
     * hidden, because a WebView with no window may defer its loading.
     */
    var hasPage by mutableStateOf(false)
        private set

    /** Whether a tool call is waiting on this page right now. Main thread only. */
    var waiting by mutableStateOf(false)
        private set

    /** Whether the sheet is up because a human check is on screen. Main thread only. */
    var checkOnScreen by mutableStateOf(false)
        private set

    private val main = Handler(Looper.getMainLooper())
    private val lock = Any()
    private var pending: Pending? = null
    private var webView: WebView? = null

    // Polling state, main thread only.
    private var startedAt = 0L
    // When this request's page first went on screen for the reader — a check, a reveal because the
    // page stayed unreadable, or the reader opening it themselves. Zero until then. The reader's
    // own budget is measured from here.
    private var viewSince = 0L
    private var pageFinished = false
    private var challengeSince = 0L
    private var stablePolls = 0
    private var blankPolls = 0
    private var lastError: String? = null
    // Whether the JavaScript probe of the moment has answered. A WebView whose renderer wedged
    // never calls back, so a watchdog turns that silence into a reset instead of a minute of waiting.
    private var probeAnswered = false
    // The reader asked to see the page (the chat menu); it then stays up until hidden or closed.
    // Every automatic reveal (a check, a page that stayed unreadable, a capture) leaves this false,
    // so the sheet closes itself when that work finishes.
    private var manuallyOpen = false
    // The reader closed the sheet themselves. Do not pop it back for the same request: a new call
    // clears this, and **Show the browser** still reveals the page when they want it again.
    private var revealSuppressed = false

    private class Pending(
        val action: String,
        val url: String?,
        val query: String?,
        val count: Int,
        val engine: String,
        val selector: String?,
        val text: String?,
        val dy: Int,
        val format: String,
        val quality: Int,
        val max: Int,
        val wait: Long
    ) {
        val latch = CountDownLatch(1)
        val done = AtomicBoolean(false)

        @Volatile var reply: String = ""

        @Volatile var cancelled: Boolean = false
    }

    override fun browse(command: String): String {
        val parsed = parseCommand(command)
                ?: return errorReply("The browser command was not understood.")
        if (parsed.action !in ACTIONS) {
            return errorReply("Unsupported browser action `${parsed.action}`.")
        }
        if (parsed.action == "open") {
            val url = parsed.url ?: return errorReply("No `url` was given to open.")
            if (!isWebUrl(url)) {
                return errorReply(
                        "Only http and https addresses can be opened; `${url.take(120)}` is not one."
                )
            }
        }
        if (parsed.action == "search") {
            if (parsed.query == null) {
                return errorReply("No `query` was given to search.")
            }
            if (parsed.engine !in SEARCH_ENGINES) {
                return errorReply(
                        "Unknown search engine `${parsed.engine}`; use `${SEARCH_ENGINES.keys.joinToString("` or `")}`."
                )
            }
        }
        if (parsed.action in SELECTOR_ACTIONS) {
            if (parsed.selector == null) {
                return errorReply("No `selector` was given for `${parsed.action}`.")
            }
        }
        if (parsed.action == "type" && parsed.text == null) {
            return errorReply("No `text` was given to type.")
        }
        if (parsed.action == "click_text" && parsed.text == null) {
            return errorReply("No `text` was given to click_text.")
        }
        if (parsed.action == "wait_for" && parsed.selector == null && parsed.text == null) {
            return errorReply("No `selector` or `text` was given to wait_for.")
        }
        if (parsed.action == "shot" && parsed.format != "jpeg" && parsed.format != "png") {
            return errorReply(
                    "Unsupported capture format `${parsed.format}`; use `jpeg` or `png`."
            )
        }
        val request =
                Pending(
                        parsed.action,
                        parsed.url,
                        parsed.query,
                        parsed.count,
                        parsed.engine,
                        parsed.selector,
                        parsed.text,
                        parsed.dy,
                        parsed.format,
                        parsed.quality,
                        parsed.max,
                        parsed.wait
                )
        synchronized(lock) {
            if (pending != null) {
                return errorReply("The browser is already busy with another page; wait for it.")
            }
            pending = request
        }
        main.post { begin(request) }
        // Every call is bounded. A page that never becomes readable, or a check nobody solves, comes
        // back as a failure instead of leaving the model waiting forever: load actions go through
        // the page and reader budgets below, while the inspection actions only snapshot an
        // already-loaded page and need much less. This latch wait is the backstop for a host whose
        // polls stopped.
        val waitMillis =
                when {
                    // A wait's own deadline is what it asked for; the backstop only has to
                    // outlast the one probe still running at that moment.
                    request.action == "wait_for" -> request.wait + WAIT_READ_MILLIS
                    request.action in LOAD_ACTIONS -> WAIT_MAX_MILLIS
                    else -> WAIT_READ_MILLIS
                }
        val completed =
                runCatching { request.latch.await(waitMillis, TimeUnit.MILLISECONDS) }
                        .getOrDefault(false)
        if (!completed) {
            // Nothing from the page arrived before the backstop, which means the poll chain itself
            // died (a JavaScript probe that never returned is the usual cause). Throw the page
            // away instead of leaving every later call to wait out its own timeout on a wedged
            // WebView.
            main.post {
                if (!request.done.get()) {
                    finish(request, errorReply(NO_ANSWER_REPLY))
                    resetPage()
                }
            }
        }
        return request.reply.ifEmpty { errorReply(NO_ANSWER_REPLY) }
    }

    override fun cancel() {
        val request = synchronized(lock) { pending } ?: return
        request.cancelled = true
        main.post {
            finish(request, errorReply("The browser tool was stopped by the user."))
        }
    }

    /**
     * The reader let a waiting check go. Only a check that is really on screen may be dismissed;
     * at any other time closing the sheet simply hides it and the call runs on. Main thread.
     */
    fun dismissCheck() {
        val request = synchronized(lock) { pending }
        if (request != null && checkOnScreen) {
            main.post {
                finish(
                        request,
                        errorReply(
                                "The user dismissed the security check, so the page was not read. Try another URL or the `fetch` tool."
                        )
                )
            }
            return
        }
        hide()
    }

    /**
     * Reveal the loaded page because the reader asked to see it. A check that is on screen stays
     * flagged, so its **Dismiss** stays available. Main thread.
     */
    fun show() {
        if (webView?.url == null) return
        putKeyboardDown()
        manuallyOpen = true
        markReaderSince(SystemClock.elapsedRealtime())
        sheetVisible = true
    }

    /** Put the page away again; it stays loaded for the model. Main thread. */
    fun hide() {
        manuallyOpen = false
        revealSuppressed = true
        sheetVisible = false
        // The reader is no longer watching, so their budget stops running; the page budget applies
        // again if this request is still waiting.
        viewSince = 0L
    }

    /** Attach the page to a Compose frame. Called on the main thread. */
    fun view(context: Context): WebView {
        val existing = webView
        if (existing != null) {
            // A factory is called only when Compose has a new frame for the page, so an
            // old parent can be removed safely. Loads do not come through here: they would
            // steal the view from the frame that is showing it.
            (existing.parent as? ViewGroup)?.removeView(existing)
            return existing
        }
        return page(context)
    }

    /** The page itself, created on first use and never taken away from a frame. */
    @SuppressLint("SetJavaScriptEnabled")
    private fun page(context: Context): WebView {
        webView?.let { return it }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            // Keep the model's cookies and storage in the app's own directory,
            // apart from any other WebView data in the process.
            runCatching { WebView.setDataDirectorySuffix("browser") }
        }
        val view = WebView(context)
        view.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            mediaPlaybackRequiresUserGesture = true
            loadWithOverviewMode = true
            useWideViewPort = true
            setSupportZoom(true)
        }
        CookieManager.getInstance().apply {
            setAcceptCookie(true)
            setAcceptThirdPartyCookies(view, true)
        }
        view.webViewClient =
                object : WebViewClient() {
                    override fun onPageStarted(view: WebView?, url: String?, favicon: Bitmap?) {
                        super.onPageStarted(view, url, favicon)
                        pageFinished = false
                        // A failure belongs to the navigation that produced it: a redirect or a
                        // retry must not inherit the previous page's error.
                        lastError = null
                        stablePolls = 0
                        blankPolls = 0
                        pageAddress = url.orEmpty()
                    }

                    override fun doUpdateVisitedHistory(
                            view: WebView?,
                            url: String?,
                            isReload: Boolean
                    ) {
                        super.doUpdateVisitedHistory(view, url, isReload)
                        pageAddress = url.orEmpty()
                    }

                    override fun onPageFinished(view: WebView?, url: String?) {
                        super.onPageFinished(view, url)
                        pageAddress = url.orEmpty()
                        if (pending == null) return
                        pageFinished = true
                    }

                    override fun onReceivedError(
                            view: WebView,
                            request: WebResourceRequest,
                            error: WebResourceError
                    ) {
                        super.onReceivedError(view, request, error)
                        if (request.isForMainFrame) {
                            lastError =
                                    if (error.errorCode == WebViewClient.ERROR_UNSUPPORTED_SCHEME)
                                            BLOCKED_SCHEME_MESSAGE
                                    else
                                            error.description?.toString()
                                                    ?: "the page could not be loaded"
                        }
                    }

                    // The renderer is a separate process; when it dies the view can never draw
                    // or answer JavaScript again, and the app is left holding a corpse. Rebuild
                    // the page and release the call instead of letting it time out slowly.
                    @TargetApi(Build.VERSION_CODES.O)
                    override fun onRenderProcessGone(
                            view: WebView?,
                            detail: RenderProcessGoneDetail?
                    ): Boolean {
                        val request = synchronized(lock) { pending }
                        if (request != null) {
                            finish(request, errorReply(RENDERER_GONE_REPLY))
                        }
                        resetPage()
                        // true: the app handled it and must not be killed with the renderer.
                        return true
                    }

                    override fun shouldOverrideUrlLoading(
                            view: WebView?,
                            request: WebResourceRequest
                    ): Boolean {
                        // Only the frame itself is guarded: an http(s) load is allowed,
                        // every other scheme is refused instead of being handed to the
                        // system, which would end in ERR_UNKNOWN_URL_SCHEME.
                        if (request.isForMainFrame && !isWebUrl(request.url.toString())) {
                            refuseNavigation(request.url.scheme.orEmpty())
                            return true
                        }
                        return false
                    }
                }
        webView = view
        hasPage = true
        return view
    }

    /** Load the current page again, from the sheet. Called on the main thread. */
    fun reload() {
        webView?.reload()
    }

    /**
     * Throw the page away and let the next call build a fresh one. Cookies and storage live in the
     * app's own WebView data, so the model keeps its browsing memory. A waiting call is released
     * with an error instead of being left on a page that will never answer. Main thread.
     */
    fun reset() {
        val request = synchronized(lock) { pending }
        if (request != null) {
            finish(request, errorReply(RESET_REPLY))
        }
        resetPage()
    }

    private fun resetPage() {
        main.removeCallbacks(poll)
        main.removeCallbacks(probeWatchdog)
        probeAnswered = false
        manuallyOpen = false
        revealSuppressed = false
        viewSince = 0L
        waiting = false
        checkOnScreen = false
        sheetVisible = false
        challengeSince = 0L
        pageFinished = false
        stablePolls = 0
        blankPolls = 0
        lastError = null
        pageAddress = ""
        val view = webView
        // WebView.destroy() expects the view to be gone from its parent already.
        (view?.parent as? ViewGroup)?.removeView(view)
        if (view != null) {
            runCatching { view.stopLoading() }
            view.destroy()
        }
        webView = null
        hasPage = false
    }

    /** Release the page when the activity goes away. Called on the main thread. */
    fun destroy() {
        val request = synchronized(lock) { pending }
        if (request != null) {
            finish(request, errorReply("The browser was closed."))
        }
        resetPage()
    }

    private fun begin(request: Pending) {
        if (pending !== request) return
        if (request.cancelled) {
            finish(request, errorReply("The browser tool was stopped by the user."))
            return
        }
        startedAt = SystemClock.elapsedRealtime()
        viewSince = if (manuallyOpen) startedAt else 0L
        pageFinished = false
        challengeSince = 0L
        stablePolls = 0
        blankPolls = 0
        lastError = null
        waiting = true
        checkOnScreen = false
        revealSuppressed = false
        if (!manuallyOpen) sheetVisible = false
        when (request.action) {
            "open", "search" -> {
                val url =
                        if (request.action == "search") {
                            searchUrl(request.query.orEmpty(), request.engine)
                        } else request.url
                if (url == null) {
                    finish(request, errorReply("No page address was given."))
                    return
                }
                page(context).loadUrl(url)
                main.postDelayed(poll, 500)
            }
            "read" -> readOnce(request)
            "page" -> pageOnce(request)
            "links" -> linksOnce(request)
            "wait_for" -> waitForOnce(request)
            "elements" -> probeOnce(request, elementsScript(request.selector.orEmpty()))
            "value" -> valueOnce(request)
            "click", "click_text", "type", "scroll", "back", "forward" -> actOnce(request)
            "shot" -> captureOnce(request)
            else -> finish(request, errorReply("Unsupported browser action `${request.action}`."))
        }
    }

    /**
     * Arm the watchdog for the JavaScript probe about to run. A WebView whose renderer wedged
     * accepts `evaluateJavascript` but never calls back, so the silence has to become a reset;
     * otherwise no timer is left alive and every later call waits out its own backstop.
     */
    private fun armProbe() {
        probeAnswered = false
        main.removeCallbacks(probeWatchdog)
        main.postDelayed(probeWatchdog, PROBE_TIMEOUT_MILLIS)
    }

    private val probeWatchdog: Runnable =
            object : Runnable {
                override fun run() {
                    if (probeAnswered) return
                    val request = synchronized(lock) { pending } ?: return
                    finish(request, errorReply(HUNG_REPLY))
                    resetPage()
                }
            }

    private val poll: Runnable =
            object : Runnable {
                override fun run() {
                    val request = synchronized(lock) { pending } ?: return
                    if (request.cancelled) {
                        finish(request, errorReply("The browser tool was stopped by the user."))
                        return
                    }
                    val elapsed = SystemClock.elapsedRealtime() - startedAt
                    if (elapsed > WAIT_MAX_MILLIS) {
                        // The absolute backstop; `inspect` normally reports a timeout far earlier.
                        // A page that outlived every budget is thrown away, not carried into the
                        // next call.
                        finish(request, errorReply(NO_ANSWER_REPLY))
                        resetPage()
                        return
                    }
                    val view = webView
                    if (view == null) {
                        finish(request, errorReply("The browser is not available."))
                        return
                    }
                    // A search is polled with the extractor itself: a redirect answers with a
                    // finished, short stub page, and reading "no results" out of that would be
                    // an answer given a second too early, about a page that is not the results.
                    val script =
                            if (request.action == "search") searchProbeScript(request.engine)
                            else SNAPSHOT_JS
                    armProbe()
                    view.evaluateJavascript(script) { raw ->
                        probeAnswered = true
                        if (synchronized(lock) { pending } !== request) return@evaluateJavascript
                        val snapshot = parseSnapshot(raw)
                        if (snapshot == null) {
                            main.postDelayed(poll, POLL_MILLIS)
                        } else {
                            inspect(request, snapshot)
                        }
                    }
                }
            }

    private fun inspect(request: Pending, snapshot: Snapshot) {
        val now = SystemClock.elapsedRealtime()
        val challenge = looksLikeChallenge(snapshot.title, snapshot.text)
        if (challenge) {
            if (challengeSince == 0L) challengeSince = now
            checkOnScreen = true
            // An automatic pass often clears in a second; reveal only a check that holds, and
            // only if the reader has not already put this request's page away. A check that is
            // never solved still ends: the reader's budget runs from the moment it appeared.
            if (now - challengeSince >= REVEAL_DELAY_MILLIS) {
                // The reader's budget runs from the moment the check appeared, or from the moment
                // the page went on screen for them if that was later.
                val since = if (viewSince != 0L) viewSince else challengeSince
                if (now - since > WAIT_READER_MILLIS) {
                    finish(request, errorReply(readerTimeout(true)))
                    return
                }
                reveal(now)
            }
            main.postDelayed(poll, POLL_MILLIS)
            return
        }
        // The page became readable, so the check is gone and there is nothing left to dismiss.
        checkOnScreen = false
        val hadCheck = challengeSince != 0L
        if (hadCheck && !sheetVisible) challengeSince = 0L
        if (request.action == "search") {
            inspectSearch(request, snapshot, now, hadCheck)
            return
        }
        if (sheetVisible) {
            // The reader is watching the page — solving a check, or a page the model wanted read.
            // They must be able to take their time, but not the whole afternoon.
            if (now - readerSince(now) > WAIT_READER_MILLIS) {
                finish(request, errorReply(readerTimeout(hadCheck)))
                return
            }
            // After the reader solves a check, the page navigates and repaints; wait for it.
            if (pageFinished && snapshot.text.isNotBlank()) {
                complete(request, snapshot)
            } else {
                main.postDelayed(poll, POLL_MILLIS)
            }
            return
        }
        val error = lastError
        if (error != null && pageFinished && snapshot.text.isBlank()) {
            finish(request, errorReply(loadFailed(request, error)))
            return
        }
        if (pageFinished && snapshot.text.isNotBlank()) {
            stablePolls += 1
            if (stablePolls >= STABLE_POLLS) {
                complete(request, snapshot)
                return
            }
        } else {
            stablePolls = 0
        }
        if (pageFinished && snapshot.text.isBlank()) {
            blankPolls += 1
            if (blankPolls >= BLANK_POLLS) {
                complete(request, snapshot)
                return
            }
        }
        // Nothing to read yet. The model's patience for a page load is bounded: either the page is
        // shown to the reader, whose own budget then takes over, or the call is given up instead of
        // waiting on a host that may never answer.
        if (now - startedAt > WAIT_LOAD_MILLIS) {
            if (!revealSuppressed) {
                reveal(now)
                main.postDelayed(poll, POLL_MILLIS)
                return
            }
            finish(request, errorReply(loadTimeout(request)))
            return
        }
        main.postDelayed(poll, POLL_MILLIS)
    }

    /**
     * Decide a search from the extractor's own output. Running the extractor on every poll
     * instead of once the page looks stable is deliberate: in mainland China `www.bing.com`
     * answers with a redirect, and the stub page in front of the results is finished, short
     * and readable — completing on it would report "no results" about a query that was never
     * asked. Only when the page's whole budget is spent does an empty list become an answer,
     * and then the reply names the page instead of the query. Main thread.
     */
    private fun inspectSearch(request: Pending, snapshot: Snapshot, now: Long, hadCheck: Boolean) {
        val items = searchItems(snapshot.items, request.count)
        if (items.isNotEmpty()) {
            finish(request, textReply(withSource(snapshot.url, items)))
            return
        }
        // A transport failure that leaves nothing to read is not an empty result set either;
        // it is unreachable, and the hint naming the other engine is the useful answer.
        val error = lastError
        if (error != null && pageFinished && snapshot.text.isBlank()) {
            finish(request, errorReply(loadFailed(request, error)))
            return
        }
        // A check page yields nothing by design, and `inspect` has already handled the check
        // itself, so this request is either still loading or looking at a page with no list.
        if (sheetVisible && now - readerSince(now) > WAIT_READER_MILLIS) {
            finish(request, errorReply(readerTimeout(hadCheck)))
            return
        }
        if (now - startedAt > WAIT_LOAD_MILLIS) {
            describeMiss(request, snapshot.url)
            return
        }
        main.postDelayed(poll, POLL_MILLIS)
    }

    /** Put this request's page on screen for the reader and start their budget. Main thread. */
    private fun reveal(now: Long) {
        if (sheetVisible || revealSuppressed) return
        putKeyboardDown()
        sheetVisible = true
        markReaderSince(now)
    }

    /**
     * Put the keyboard away before the sheet takes the screen. The page is laid out in the window
     * above the keyboard, so a sheet revealed while it is up is shorter than it should be, and a
     * capture taken then records that shrunken page. Main thread.
     */
    private fun putKeyboardDown() {
        val window = (context as? Activity)?.window ?: return
        WindowInsetsControllerCompat(window, window.decorView)
                .hide(WindowInsetsCompat.Type.ime())
    }

    /** Remember when the reader first saw this request's page. Main thread. */
    private fun markReaderSince(now: Long) {
        if (viewSince == 0L) viewSince = now
    }

    private fun readerSince(now: Long): Long = if (viewSince != 0L) viewSince else now

    private fun readerTimeout(checked: Boolean): String =
            if (checked) {
                "The security check was not completed within ${WAIT_READER_MILLIS / 1000} seconds, " +
                        "so the page was not read. Solve the check, then call `read`."
            } else {
                "The page stayed unreadable for ${WAIT_READER_MILLIS / 1000} seconds after it was " +
                        "shown, so it was not read. It may still be loading; call `read` again shortly."
            }

    private fun loadTimeout(request: Pending): String {
        val seconds = WAIT_LOAD_MILLIS / 1000
        if (request.action == "search") {
            return "The search page at `${endpointHost(request.engine)}` did not become readable " +
                    "within $seconds seconds. ${engineHint(request.engine)}"
        }
        return "The page did not become readable within $seconds seconds; it may be slow or " +
                "offline. Try another URL, or use the `fetch` tool."
    }

    private fun complete(request: Pending, snapshot: Snapshot) {
        if (request.action != "search") {
            finish(request, textReply(pageText(snapshot)))
            return
        }
        val view = webView
        if (view == null) {
            finish(request, textReply(pageText(snapshot)))
            return
        }
        armProbe()
        view.evaluateJavascript(searchScript(request.engine)) { raw ->
            probeAnswered = true
            if (synchronized(lock) { pending } !== request) return@evaluateJavascript
            // The page is asked for at most twenty results; honour the count the model
            // actually gave. Blocks are separated by a blank line.
            val kept = searchItems(stringResult(raw), request.count)
            if (kept.isNotEmpty()) {
                finish(request, textReply(withSource(view.url, kept)))
            } else {
                // No block was read, which does not mean the query found nothing: a check,
                // a consent interstitial or a regional landing page arrives exactly like
                // this. Name the page that answered instead of inventing an empty result.
                describeMiss(request, view.url)
            }
        }
    }

    /**
     * Say which page a search actually reached when no result block could be read from it.
     * One extra probe, and only on a miss, so a hit costs nothing. Main thread.
     */
    private fun describeMiss(request: Pending, url: String?) {
        val view = webView
        if (view == null) {
            finish(request, textReply(noListReply(request.engine, url.orEmpty(), null)))
            return
        }
        armProbe()
        view.evaluateJavascript(SEARCH_SHAPE_JS) { raw ->
            probeAnswered = true
            if (synchronized(lock) { pending } !== request) return@evaluateJavascript
            val shape = runCatching { JSONObject(raw.orEmpty()) }.getOrNull()
            finish(request, textReply(noListReply(request.engine, url.orEmpty(), shape)))
        }
    }

    private fun noListReply(engine: String, url: String, shape: JSONObject?): String {
        val address = shape?.optString("u")?.takeIf { it.isNotEmpty() } ?: url
        val title = shape?.optString("t").orEmpty()
        val text = shape?.optString("x").orEmpty()
        val page = if (title.isEmpty()) "`$address`" else "`$title` — `$address`"
        if (looksLikeChallenge(title, text)) {
            return "`$engine` answered with a check instead of results: $page. Ask the user to " +
                    "open the browser (menu: Show The Browser) and complete the check, then read " +
                    "the page with `browser.read`, or retry `web_search` with the other engine."
        }
        val blocks = shape?.optInt("a") ?: 0
        val rows = shape?.optInt("n") ?: 0
        val heads = shape?.optInt("h") ?: 0
        return "`$engine` reached $page, but no results list ever appeared on it " +
                "($blocks result block(s), $rows row(s), $heads heading(s)), so nothing was read. " +
                "That is the page, not the query: open it with `browser.open` to see what it " +
                "asks for, or retry `web_search` with the other engine."
    }

    private fun readOnce(request: Pending) {
        val view = page(context)
        if (view.url == null) {
            finish(request, errorReply("No page is open yet; use `open` first."))
            return
        }
        armProbe()
        view.evaluateJavascript(SNAPSHOT_JS) { raw ->
            probeAnswered = true
            if (synchronized(lock) { pending } !== request) return@evaluateJavascript
            val snapshot = parseSnapshot(raw)
            if (snapshot == null) {
                finish(request, errorReply("The page could not be read."))
            } else {
                complete(request, snapshot)
            }
        }
    }

    private fun linksOnce(request: Pending) {
        val view = page(context)
        if (view.url == null) {
            finish(request, errorReply("No page is open yet; use `open` first."))
            return
        }
        armProbe()
        view.evaluateJavascript(LINKS_JS) { raw ->
            probeAnswered = true
            if (synchronized(lock) { pending } !== request) return@evaluateJavascript
            finish(request, textReply(stringResult(raw).trim()))
        }
    }

    /**
     * Wait for a selector or for a text to appear, checking every half second. This is how a page
     * that updates in place — a click that never navigates — is seen once the new content is really
     * there, which no page callback reports. Once the target is present the page is read, so the
     * answer has the same shape as every other page action. Main thread.
     */
    private fun waitForOnce(request: Pending) {
        val view = page(context)
        if (view.url == null) {
            finish(request, errorReply("No page is open yet; use `open` first."))
            return
        }
        waitProbe(request)
    }

    private fun waitProbe(request: Pending) {
        val view = webView
        if (view == null) {
            finish(request, errorReply("The browser page is not available."))
            return
        }
        val script =
                request.text?.let { text -> waitTextScript(text) }
                        ?: waitForScript(request.selector.orEmpty())
        armProbe()
        view.evaluateJavascript(script) { raw ->
            probeAnswered = true
            if (synchronized(lock) { pending } !== request) return@evaluateJavascript
            val answer = runCatching { JSONObject(raw.orEmpty()) }.getOrNull()
            when {
                answer == null ->
                        finish(request, errorReply("The page could not be checked for that target."))
                answer.has("e") -> finish(request, errorReply(answer.optString("e")))
                answer.optBoolean("f") -> readOnce(request)
                SystemClock.elapsedRealtime() - startedAt >= request.wait ->
                        finish(request, errorReply(waitTimeout(request)))
                else -> main.postDelayed({ waitProbe(request) }, WAIT_FOR_POLL_MILLIS)
            }
        }
    }

    private fun waitTimeout(request: Pending): String {
        val target = request.text?.let { "`$it`" } ?: "`${request.selector.orEmpty()}`"
        val waited =
                if (request.wait >= 1000) "${request.wait / 1000} seconds" else "${request.wait} ms"
        return "$target did not appear within $waited, so the page was not read. " +
                "Use `elements` to see what the page has now, or `page` to see which page it is."
    }

    /** The page's address, title and text, as JSON: the model's way to tell which page it has. */
    private fun pageOnce(request: Pending) {
        val view = page(context)
        if (view.url == null) {
            finish(request, errorReply("No page is open yet; use `open` first."))
            return
        }
        armProbe()
        view.evaluateJavascript(SNAPSHOT_JS) { raw ->
            probeAnswered = true
            if (synchronized(lock) { pending } !== request) return@evaluateJavascript
            val snapshot = parseSnapshot(raw)
            if (snapshot == null) {
                finish(request, errorReply("The page could not be read."))
            } else {
                // The reply envelope carries the snapshot as a JSON string, because the host's own
                // `text` key would otherwise be taken for the page body.
                val page =
                        JSONObject()
                                .put("url", snapshot.url)
                                .put("title", snapshot.title)
                                .put("text", snapshot.text)
                                .toString()
                finish(request, textReply(page))
            }
        }
    }

    /** A read-only JavaScript answer: `elements` does not wait for a page to settle. */
    private fun probeOnce(request: Pending, script: String) {
        val view = page(context)
        if (view.url == null) {
            finish(request, errorReply("No page is open yet; use `open` first."))
            return
        }
        armProbe()
        view.evaluateJavascript(script) { raw ->
            probeAnswered = true
            if (synchronized(lock) { pending } !== request) return@evaluateJavascript
            finish(request, textReply(stringResult(raw)))
        }
    }

    /**
     * The field's value. This is the one probe whose answer may legitimately be empty, so success
     * and failure travel as separate JSON keys instead of one string.
     */
    private fun valueOnce(request: Pending) {
        val view = page(context)
        if (view.url == null) {
            finish(request, errorReply("No page is open yet; use `open` first."))
            return
        }
        armProbe()
        view.evaluateJavascript(valueScript(request.selector.orEmpty())) { raw ->
            probeAnswered = true
            if (synchronized(lock) { pending } !== request) return@evaluateJavascript
            val value = runCatching { JSONObject(raw.orEmpty()) }.getOrNull()
            when {
                value == null -> finish(request, errorReply("The field could not be read."))
                value.has("e") -> finish(request, errorReply(value.optString("e")))
                else -> finish(request, textReply(value.optString("v")))
            }
        }
    }

    /**
     * Click, type, scroll or walk history on the loaded page, then report the page's text. The page
     * counts as settled before the action, so the ordinary poll decides when it settles after: a
     * click that starts a navigation clears `pageFinished`, and a check that appears is revealed
     * exactly as it would be after `open`. Main thread.
     */
    private fun actOnce(request: Pending) {
        val view = page(context)
        if (view.url == null) {
            finish(request, errorReply("No page is open yet; use `open` first."))
            return
        }
        pageFinished = true
        stablePolls = 0
        blankPolls = 0
        challengeSince = 0
        lastError = null
        if (request.action == "back" || request.action == "forward") {
            val forward = request.action == "forward"
            if (forward && !view.canGoForward()) {
                finish(
                        request,
                        errorReply("There is no later page in this session to go forward to.")
                )
                return
            }
            if (!forward && !view.canGoBack()) {
                finish(
                        request,
                        errorReply("There is no previous page in this session to go back to.")
                )
                return
            }
            if (forward) view.goForward() else view.goBack()
            main.postDelayed(poll, ACT_SETTLE_MILLIS)
            return
        }
        val script =
                when (request.action) {
                    "click" -> clickScript(request.selector.orEmpty())
                    "click_text" -> clickTextScript(request.text.orEmpty())
                    "type" -> typeScript(request.selector.orEmpty(), request.text.orEmpty())
                    "scroll" -> SCROLL_JS_PREFIX + request.dy + SCROLL_JS_SUFFIX
                    else -> {
                        finish(request, errorReply("Unsupported browser action `${request.action}`."))
                        return
                    }
                }
        armProbe()
        view.evaluateJavascript(script) { raw ->
            probeAnswered = true
            if (synchronized(lock) { pending } !== request) return@evaluateJavascript
            val failure = stringResult(raw).trim()
            if (failure.isNotEmpty()) {
                finish(request, errorReply(failure))
                return@evaluateJavascript
            }
            main.postDelayed(poll, ACT_SETTLE_MILLIS)
        }
    }

    private fun clickScript(selector: String): String =
            """(function(){
  $NEARBY_JS
  try {
    var el = document.querySelector(${JSONObject.quote(selector)});
    if (!el) {
      var near = nearby(${JSONObject.quote(selector)});
      return near.length
        ? 'Nothing on the page matches that selector. Nearby: ' + near.join(', ')
        : 'Nothing on the page matches that selector.';
    }
    el.scrollIntoView({block: 'center'});
    el.click();
    return '';
  } catch (e) { return 'The click failed: ' + String(e); }
})()"""

    /** A click chosen by what the element says, not by a selector the model had to guess. */
    private fun clickTextScript(text: String): String =
            """(function(){
  try {
    var want = ${JSONObject.quote(text)}.replace(/\s+/g, ' ').trim().toLowerCase();
    var nodes = document.querySelectorAll('a, button, [role="button"], input[type="submit"], input[type="button"], summary, label');
    var exact = null, partial = null, seen = [];
    for (var i = 0; i < nodes.length && i < 800; i++) {
      var el = nodes[i];
      var say = (el.innerText || el.value || el.getAttribute('aria-label') || '')
        .replace(/\s+/g, ' ').trim();
      if (!say) continue;
      if (seen.length < 6) seen.push(say.length > 40 ? say.slice(0, 40) + '…' : say);
      var low = say.toLowerCase();
      if (!exact && low === want) exact = el;
      if (!partial && (low.indexOf(want) >= 0 || want.indexOf(low) >= 0)) partial = el;
      if (exact) break;
    }
    var el = exact || partial;
    if (!el) {
      return 'Nothing clickable says `' + ${JSONObject.quote(text)} + '`. Clickable text: '
        + seen.join(', ');
    }
    el.scrollIntoView({block: 'center'});
    el.click();
    return '';
  } catch (e) { return 'The click failed: ' + String(e); }
})()"""

    /** What the page really contains, so a selector is read off the DOM instead of guessed. */
    private fun elementsScript(selector: String): String =
            """(function(){
  $NEARBY_JS
  function line(n, el) {
    var keys = ['id', 'class', 'name', 'type', 'href', 'value', 'role', 'aria-label', 'placeholder'];
    var parts = [];
    for (var k = 0; k < keys.length; k++) {
      var v = el.getAttribute(keys[k]);
      if (v == null || v === '') continue;
      v = String(v).replace(/\s+/g, ' ').trim();
      if (v.length > 120) v = v.slice(0, 120) + '…';
      parts.push(keys[k] + '="' + v.replace(/"/g, "'") + '"');
    }
    var text = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
    if (text.length > 120) text = text.slice(0, 120) + '…';
    var out = n + '. <' + el.tagName.toLowerCase() + '>';
    if (parts.length) out += ' ' + parts.join(' ');
    if (text) out += ' | ' + text;
    return out;
  }
  try {
    var nodes = document.querySelectorAll(${JSONObject.quote(selector)});
    if (!nodes.length) {
      var near = nearby(${JSONObject.quote(selector)});
      return near.length
        ? 'Nothing on the page matches that selector. Nearby: ' + near.join(', ')
        : 'Nothing on the page matches that selector.';
    }
    var out = [], n = 0;
    for (var i = 0; i < nodes.length && i < 40; i++) out.push(line(++n, nodes[i]));
    if (nodes.length > n) out.push('… ' + (nodes.length - n) + ' more match this selector.');
    return out.join('\n');
  } catch (e) { return 'That selector could not be used: ' + String(e); }
})()"""

    private fun valueScript(selector: String): String =
            """(function(){
  try {
    var el = document.querySelector(${JSONObject.quote(selector)});
    if (!el) return {e: 'Nothing on the page matches that selector.'};
    if (!('value' in el)) {
      return {e: 'The element is a <' + el.tagName.toLowerCase() + '>, which has no value.'};
    }
    return {v: String(el.value)};
  } catch (e) { return {e: 'The value could not be read: ' + String(e)}; }
})()"""

    private fun waitForScript(selector: String): String =
            """(function(){
  try {
    var el = document.querySelector(${JSONObject.quote(selector)});
    if (!el) return {f: false};
    return {f: el.getClientRects().length > 0 || el.offsetWidth > 0 || el.offsetHeight > 0};
  } catch (e) { return {e: 'That selector could not be used: ' + String(e)}; }
})()"""

    /**
     * Wait for text anywhere visible on the page. `innerText` leaves hidden text out, so
     * markup that exists but is folded away does not count as having appeared.
     */
    private fun waitTextScript(text: String): String =
            """(function(){
  try {
    var body = document.body;
    if (!body) return {f: false};
    var say = (body.innerText || '').replace(/\s+/g, ' ').toLowerCase();
    var want = ${JSONObject.quote(text)}.replace(/\s+/g, ' ').trim().toLowerCase();
    return {f: want.length > 0 && say.indexOf(want) >= 0};
  } catch (e) { return {e: 'The page could not be read: ' + String(e)}; }
})()"""

    private fun typeScript(selector: String, text: String): String =
            """(function(){
  $NEARBY_JS
  try {
    var el = document.querySelector(${JSONObject.quote(selector)});
    if (!el) {
      var near = nearby(${JSONObject.quote(selector)});
      return near.length
        ? 'Nothing on the page matches that selector. Nearby: ' + near.join(', ')
        : 'Nothing on the page matches that selector.';
    }
    var proto = (el instanceof HTMLTextAreaElement)
      ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    var setter = Object.getOwnPropertyDescriptor(proto, 'value').set;
    setter.call(el, ${JSONObject.quote(text)});
    el.dispatchEvent(new Event('input', {bubbles: true}));
    el.dispatchEvent(new Event('change', {bubbles: true}));
    return '';
  } catch (e) { return 'The field could not be typed into: ' + String(e); }
})()"""

    /**
     * Capture the page for the model. The page only draws at its on-screen size, so it is revealed
     * first; the sheet closes itself afterwards because this request is not manually opened.
     * Main thread.
     */
    private fun captureOnce(request: Pending) {
        val view = page(context)
        if (view.url == null) {
            finish(request, errorReply("No page is open yet; use `open` first."))
            return
        }
        reveal(SystemClock.elapsedRealtime())
        capture(request, 0)
    }

    private fun capture(request: Pending, attempt: Int) {
        if (request.done.get()) return
        val view = webView
        if (view == null) {
            finish(request, errorReply("The browser page is not available."))
            return
        }
        // A hidden sheet lays the page out one dp wide, and a capture of that is worthless. Wait a
        // few frames for the reveal to reach the layout before giving up.
        val width = view.width
        val height = view.height
        if (width < MIN_CAPTURE_WIDTH || height < MIN_CAPTURE_WIDTH) {
            captureRetry(request, attempt, NOT_ON_SCREEN_REPLY)
            return
        }
        // The keyboard shrinks the window while it leaves, so an early capture can be short. Wait
        // for that inset to go, within the same retry budget.
        val insets = ViewCompat.getRootWindowInsets(view)
        if (insets != null
                && insets.isVisible(WindowInsetsCompat.Type.ime())
                && attempt < CAPTURE_ATTEMPTS) {
            main.postDelayed({ capture(request, attempt + 1) }, CAPTURE_DELAY_MILLIS)
            return
        }
        val window = (context as? Activity)?.window
        if (window == null) {
            finish(request, errorReply(CAPTURE_FAILED_REPLY))
            return
        }
        // Copy the window's surface, which is what the reader sees. The WebView's pixels live
        // there, rasterized for the compositor; drawing the view onto a software canvas after a
        // scroll was what produced a white image.
        val location = IntArray(2)
        view.getLocationInWindow(location)
        val source = Rect(location[0], location[1], location[0] + width, location[1] + height)
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val started =
                runCatching {
                    PixelCopy.request(
                            window,
                            source,
                            bitmap,
                            { result ->
                                if (request.done.get()) {
                                    bitmap.recycle()
                                    return@request
                                }
                                if (result != PixelCopy.SUCCESS) {
                                    bitmap.recycle()
                                    captureRetry(request, attempt, CAPTURE_FAILED_REPLY)
                                    return@request
                                }
                                // A uniformly blank frame means the page did not paint. Retry, and
                                // after the retries say so, rather than hand the model a white
                                // picture that looks like a real capture.
                                if (looksBlank(bitmap)) {
                                    bitmap.recycle()
                                    captureRetry(request, attempt, BLANK_CAPTURE_REPLY)
                                    return@request
                                }
                                deliver(request, view, bitmap)
                            },
                            main
                    )
                }
        started.onFailure {
            bitmap.recycle()
            captureRetry(request, attempt, CAPTURE_FAILED_REPLY)
        }
    }

    /** Scale, encode and answer one captured frame, then release it. Main thread. */
    private fun deliver(request: Pending, view: WebView, bitmap: Bitmap) {
        val scaled = scale(bitmap, request.max)
        val bytes = encode(scaled, request.format, request.quality)
        val reply =
                JSONObject()
                        .put("image", Base64.encodeToString(bytes, Base64.NO_WRAP))
                        .put("width", scaled.width)
                        .put("height", scaled.height)
                        .put("url", view.url.orEmpty())
                        .toString()
        if (scaled !== bitmap) bitmap.recycle()
        scaled.recycle()
        finish(request, reply)
    }

    /** Try the capture again while attempts remain, otherwise report why it failed. Main thread. */
    private fun captureRetry(request: Pending, attempt: Int, failure: String) {
        if (request.done.get()) return
        if (attempt < CAPTURE_ATTEMPTS) {
            main.postDelayed({ capture(request, attempt + 1) }, CAPTURE_DELAY_MILLIS)
        } else {
            finish(request, errorReply(failure))
        }
    }

    private fun looksBlank(bitmap: Bitmap): Boolean {
        // Dense enough that text on a real page is sampled, coarse enough to stay cheap. A frame
        // counts as blank only when every sampled pixel is the same colour.
        val stepX = maxOf(1, bitmap.width / 32)
        val stepY = maxOf(1, bitmap.height / 32)
        val first = bitmap.getPixel(0, 0)
        var y = 0
        while (y < bitmap.height) {
            var x = 0
            while (x < bitmap.width) {
                if (bitmap.getPixel(x, y) != first) return false
                x += stepX
            }
            y += stepY
        }
        return true
    }

    private fun scale(bitmap: Bitmap, max: Int): Bitmap {
        val longest = maxOf(bitmap.width, bitmap.height)
        if (longest <= max) return bitmap
        val ratio = max.toFloat() / longest
        return Bitmap.createScaledBitmap(
                bitmap,
                maxOf(1, (bitmap.width * ratio).toInt()),
                maxOf(1, (bitmap.height * ratio).toInt()),
                true
        )
    }

    private fun encode(bitmap: Bitmap, format: String, quality: Int): ByteArray {
        val output = ByteArrayOutputStream()
        if (format == "png") {
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, output)
        } else {
            bitmap.compress(Bitmap.CompressFormat.JPEG, quality, output)
        }
        return output.toByteArray()
    }

    private fun finish(request: Pending, reply: String) {
        if (!request.done.compareAndSet(false, true)) return
        request.reply = reply
        synchronized(lock) {
            if (pending === request) pending = null
        }
        main.removeCallbacks(poll)
        waiting = false
        checkOnScreen = false
        if (!manuallyOpen) sheetVisible = false
        runCatching { CookieManager.getInstance().flush() }
        request.latch.countDown()
    }

    private fun pageText(snapshot: Snapshot): String {
        val head =
                listOf(snapshot.title.trim(), snapshot.url.trim())
                        .filter { it.isNotEmpty() }
                        .joinToString("\n")
        val body = snapshot.text.trim()
        return when {
            head.isEmpty() -> body
            body.isEmpty() -> head
            else -> "$head\n\n$body"
        }
    }

    /**
     * Name the engine a search actually answered from, so the list's provenance is never a
     * guess: the model names an engine per call, and this confirms which page really served it
     * (an engine may redirect, or a network may rewrite the address). Main thread.
     */
    private fun withSource(pageUrl: String?, results: String): String {
        if (results.isEmpty()) return results
        val origin =
                pageUrl?.let { runCatching { Uri.parse(it) }.getOrNull() }
                        ?.let { uri ->
                            val scheme = uri.scheme?.lowercase()
                            val host = uri.host?.takeIf { it.isNotEmpty() }
                            if (scheme == "http" || scheme == "https") {
                                host?.let { "$scheme://$it" }
                            } else {
                                null
                            }
                        }
        return if (origin == null) results else "$results\n\nSource: $origin"
    }

    private fun loadFailed(request: Pending, error: String): String {
        val message = "The page could not be loaded: $error"
        return if (request.action == "search") "$message ${engineHint(request.engine)}" else message
    }

    /**
     * A search's failure says which engine failed and which one to try next, so the model can
     * move to a reachable engine instead of abandoning the query. Main thread.
     */
    private fun engineHint(engine: String): String {
        val other = if (engine == "bing") "duckduckgo" else "bing"
        return "If this network cannot reach `${endpointHost(engine)}`, retry `web_search` with " +
                "`engine` set to `$other`."
    }

    private fun endpointHost(engine: String): String {
        val endpoint = SEARCH_ENGINES[engine] ?: SEARCH_ENGINES.getValue(SEARCH_DEFAULT_ENGINE)
        return Uri.parse(endpoint).host ?: engine
    }

    private fun searchScript(engine: String): String =
            if (engine == "bing") SEARCH_BING_JS else SEARCH_JS

    /** The result blocks a search extracted, honouring the count the model gave. */
    private fun searchItems(raw: String, count: Int): String =
            raw.trim().split("\n\n").filter { it.isNotBlank() }.take(count).joinToString("\n\n")

    /**
     * The poll script for a search: address, title and text (so a check is still seen) plus
     * whatever the engine's extractor reads right now. One evaluation per poll.
     */
    private fun searchProbeScript(engine: String): String {
        val extract = if (engine == "bing") SEARCH_BING_JS else SEARCH_JS
        return """(function(){
  var t = '', u = '', x = '';
  try { t = document.title || ''; } catch (e) {}
  try { u = location.href || ''; } catch (e) {}
  try { x = document.body ? (document.body.innerText || '') : ''; } catch (e) {}
  if (x.length > 14000) x = x.slice(0, 14000);
  var it = $extract;
  return {t: t, u: u, x: x, it: String(it || '')};
})()"""
    }

    private fun searchUrl(query: String, engine: String): String {
        val encoded = runCatching { URLEncoder.encode(query, "UTF-8") }.getOrDefault(query)
        val endpoint = SEARCH_ENGINES[engine] ?: SEARCH_ENGINES.getValue(SEARCH_DEFAULT_ENGINE)
        return "$endpoint?q=$encoded"
    }

    private fun isWebUrl(url: String): Boolean {
        val scheme = Uri.parse(url).scheme?.lowercase() ?: return false
        return scheme == "http" || scheme == "https"
    }

    /**
     * A navigation left the web (intent://, tel:, market:, javascript: …). Refuse it, and release a
     * waiting tool call with a sentence that names the scheme, instead of the WebView's own
     * ERR_UNKNOWN_URL_SCHEME, which says nothing about what happened.
     */
    private fun refuseNavigation(scheme: String) {
        val label = if (scheme.isEmpty()) "an unknown-scheme link" else "a `$scheme:` link"
        lastError = BLOCKED_SCHEME_MESSAGE
        val request = synchronized(lock) { pending }
        // While a person is looking at the page (a check, or a page they asked to see), a
        // blocked hop is just ignored: yanking the sheet away would be worse than the hop.
        if (request != null && !sheetVisible) {
            finish(
                    request,
                    errorReply(
                            "The page tried to open $label, which this browser does not follow; the "
                                    + "site may be malicious or trying to launch another app."
                    )
            )
        }
    }

    private fun looksLikeChallenge(title: String, text: String): Boolean {
        // Real articles are long; a check page is a short notice. The length guard
        // keeps a page that merely mentions "captcha" from raising the sheet.
        val haystack = (title + "\n" + text).lowercase()
        if (haystack.length > CHALLENGE_TEXT_LIMIT) return false
        return CHALLENGE_MARKERS.any { haystack.contains(it) }
    }

    private fun parseSnapshot(raw: String?): Snapshot? {
        if (raw == null || raw == "null" || raw.isBlank()) return null
        return runCatching {
                    val value = JSONObject(raw)
                    Snapshot(
                            value.optString("t", ""),
                            value.optString("u", ""),
                            value.optString("x", ""),
                            value.optString("it", "")
                    )
                }
                .getOrNull()
    }

    private fun stringResult(raw: String?): String {
        if (raw == null || raw == "null" || raw.isBlank()) return ""
        return runCatching { JSONTokener(raw).nextValue() as? String ?: "" }.getOrDefault("")
    }

    private fun parseCommand(raw: String): Command? {
        val value = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val action = value.optString("action", "").trim()
        if (action.isEmpty()) return null
        fun text(key: String): String? =
                if (value.isNull(key)) null
                else value.optString(key, "").trim().takeIf { it.isNotEmpty() }
        // The typed text is kept as it is: a leading space, or an empty string meant to clear a
        // field, is legitimate input, not a malformed argument.
        val typed = if (value.isNull("text")) null else value.optString("text", "")
        val format = text("format")?.lowercase()?.let { if (it == "jpg") "jpeg" else it } ?: "jpeg"
        return Command(
                action,
                text("url"),
                text("query"),
                value.optInt("count", 10).coerceIn(1, 20),
                text("engine")?.lowercase() ?: SEARCH_DEFAULT_ENGINE,
                text("selector"),
                typed,
                value.optInt("dy", SCROLL_DEFAULT).coerceIn(-SCROLL_LIMIT, SCROLL_LIMIT),
                format,
                value.optInt("quality", CAPTURE_DEFAULT_QUALITY).coerceIn(1, 100),
                value.optInt("max", CAPTURE_DEFAULT_MAX).coerceIn(200, 4000),
                value.optLong("wait", WAIT_FOR_DEFAULT_MILLIS)
                        .coerceIn(WAIT_FOR_MIN_MILLIS, WAIT_FOR_MAX_MILLIS)
        )
    }

    private fun textReply(text: String): String = JSONObject().put("text", text).toString()

    private fun errorReply(message: String): String =
            JSONObject().put("error", message).toString()

    private class Command(
        val action: String,
        val url: String?,
        val query: String?,
        val count: Int,
        val engine: String,
        val selector: String?,
        val text: String?,
        val dy: Int,
        val format: String,
        val quality: Int,
        val max: Int,
        val wait: Long
    )

    private class Snapshot(
            val title: String,
            val url: String,
            val text: String,
            /** A search's extracted blocks; empty for every other action. */
            val items: String = ""
    )

    private companion object {
        val ACTIONS =
                setOf(
                        "open",
                        "read",
                        "page",
                        "links",
                        "elements",
                        "value",
                        "search",
                        "click",
                        "click_text",
                        "type",
                        "scroll",
                        "back",
                        "forward",
                        "shot",
                        "wait_for"
                )
        // Actions that require a CSS selector. `click_text` carries `text` instead.
        val SELECTOR_ACTIONS = setOf("click", "type", "elements", "value")
        // Actions that may wait on a whole page load: a click or a history hop can navigate.
        val LOAD_ACTIONS = setOf("open", "search", "click", "click_text", "back", "forward")
        const val SCROLL_DEFAULT = 600
        const val SCROLL_LIMIT = 20_000
        const val CAPTURE_DEFAULT_QUALITY = 85
        const val CAPTURE_DEFAULT_MAX = 1600
        // An action's own JavaScript runs at once; this lets a navigation it started show up before
        // the first probe, so the page is not reported as settled too early.
        const val ACT_SETTLE_MILLIS = 700L
        // A revealed sheet lays the page out on the next frame; the capture waits a few.
        const val CAPTURE_DELAY_MILLIS = 250L
        const val CAPTURE_ATTEMPTS = 4
        // Under this the page is not really on screen (a hidden sheet lays it out one dp wide).
        const val MIN_CAPTURE_WIDTH = 32
        // A page that has not become readable in this long is not going to arrive by itself: it is
        // either shown to the reader (whose budget then takes over) or reported as a timeout.
        const val WAIT_LOAD_MILLIS = 15_000L
        // Once the reader is involved — a check on screen, or the page revealed for them — they get
        // this long to finish, never the whole afternoon.
        const val WAIT_READER_MILLIS = 60_000L
        // `read`, `page`, `elements` and `value` only snapshot an already-loaded page; anything
        // slower has failed.
        const val WAIT_READ_MILLIS = 10_000L
        // An explicit wait looks for its own target until its own deadline, never longer.
        const val WAIT_FOR_DEFAULT_MILLIS = 5_000L
        const val WAIT_FOR_MIN_MILLIS = 100L
        const val WAIT_FOR_MAX_MILLIS = 30_000L
        const val WAIT_FOR_POLL_MILLIS = 500L
        // The absolute cap for a load call: both budgets plus a poll tick. Core's own outer guard
        // only fires if this one somehow does not.
        const val WAIT_MAX_MILLIS = WAIT_LOAD_MILLIS + WAIT_READER_MILLIS + 2_000L
        const val REVEAL_DELAY_MILLIS = 1200L
        // A JavaScript probe that has not answered by then belongs to a wedged renderer. It is
        // short enough to recover inside one tool call, and long enough for a heavy page snapshot.
        const val PROBE_TIMEOUT_MILLIS = 8_000L
        const val POLL_MILLIS = 600L
        const val STABLE_POLLS = 2
        const val BLANK_POLLS = 3
        const val CHALLENGE_TEXT_LIMIT = 6000

        const val BLOCKED_SCHEME_MESSAGE =
                "the page tried to open a link scheme this browser does not follow; the site may " +
                        "be malicious or trying to launch another app"

        // Replies that accompany a reset. Each names what happened, because the model's next
        // action depends on whether retrying is enough.
        const val NO_ANSWER_REPLY =
                "The browser did not answer in time, so the page was reset. Try again."
        const val HUNG_REPLY =
                "The browser page stopped responding, so it was reset. Try again."
        const val RENDERER_GONE_REPLY =
                "The browser's page process stopped, so the page was reset. Try again."
        const val RESET_REPLY =
                "The browser page was reset while the model was waiting. Call the browser tool again."
        const val NOT_ON_SCREEN_REPLY =
                "The page could not be captured: the browser is not on screen, so it has no visible " +
                        "size. It stays hidden because it was closed during this page; ask the user to " +
                        "show the browser, then try the capture again."
        const val CAPTURE_FAILED_REPLY =
                "The page could not be captured: the window refused to give up its pixels. Show " +
                        "the browser and try the capture again."
        const val BLANK_CAPTURE_REPLY =
                "The page captured blank, so nothing was written; it may still be painting. Call " +
                        "`browser.shot` again shortly."
        // The search pages this build can drive. `duckduckgo` has the better index but
        // mainland networks cannot reach it; `bing` is `www.bing.com`, which those networks
        // redirect to `cn.bing.com` and which stays global elsewhere. The model names one per
        // call, so it always knows which page it is reading.
        val SEARCH_ENGINES =
                mapOf(
                        "duckduckgo" to "https://html.duckduckgo.com/html/",
                        "bing" to "https://www.bing.com/search"
                )
        const val SEARCH_DEFAULT_ENGINE = "duckduckgo"

        // A check page's own wording. The length guard keeps article prose safe.
        val CHALLENGE_MARKERS =
                listOf(
                        "just a moment",
                        "verify you are human",
                        "verifying your browser",
                        "checking your browser",
                        "checking if the site connection is secure",
                        "ddos protection by",
                        "cf-challenge",
                        "anomaly-modal",
                        "attention required",
                        "unusual traffic",
                        "enable javascript and cookies to continue",
                        "are you a robot",
                        "security verification",
                        "bot verification",
                        "captcha"
                )

        const val SCROLL_JS_PREFIX =
                """(function(){
  window.scrollBy(0, """
        const val SCROLL_JS_SUFFIX = "); return ''; })()"

        const val SNAPSHOT_JS =
                """(function(){
  var t = '', u = '', x = '';
  try { t = document.title || ''; } catch (e) {}
  try { u = location.href || ''; } catch (e) {}
  try { x = document.body ? (document.body.innerText || '') : ''; } catch (e) {}
  if (x.length > 14000) x = x.slice(0, 14000);
  return {t: t, u: u, x: x};
})()"""

        // The engine's result anchors carry their real address in `uddg`.
        const val SEARCH_JS =
                """(function(){
  var out = [];
  function real(href) {
    try {
      var u = new URL(href, location.href);
      if (u.hostname.indexOf('duckduckgo.com') >= 0 && u.pathname === '/l/') {
        return u.searchParams.get('uddg') || href;
      }
    } catch (e) {}
    return href;
  }
  var anchors = document.querySelectorAll('a.result__a');
  for (var i = 0; i < anchors.length && out.length < 15; i++) {
    var a = anchors[i];
    var block = a.closest('.result');
    var sn = block ? block.querySelector('.result__snippet') : null;
    var title = (a.innerText || a.textContent || '').replace(/\s+/g, ' ').trim();
    if (!title) continue;
    var line = (out.length + 1) + '. ' + title + '\n' + real(a.href);
    if (sn) {
      var snippet = (sn.innerText || sn.textContent || '').replace(/\s+/g, ' ').trim();
      if (snippet) line += '\n' + snippet;
    }
    out.push(line);
  }
  return out.join('\n\n');
})()"""

        // Bing results (`cn.bing.com`, where `www.bing.com` redirects): `li.b_algo` rows. Two
        // title shapes are in the wild — desktop puts the anchor *inside* the heading
        // (`h2 > a`), and the mobile layout an Android WebView is served puts it *around* it
        // (`a > h2` inside `.b_algoheader`). Heading and link are therefore resolved separately,
        // so neither shape has to match one selector. Bing also wraps some addresses in
        // `bing.com/ck/a?…&u=a1<base64url>`; unwrap them, so the model gets the real address
        // instead of a redirect that only works from Bing.
        const val SEARCH_BING_JS =
                """(function(){
  var out = [];
  function real(href) {
    try {
      var u = new URL(href, location.href);
      if (u.hostname.indexOf('bing.com') >= 0 && u.pathname.indexOf('/ck/a') === 0) {
        var raw = u.searchParams.get('u') || '';
        if (raw.indexOf('a1') === 0) {
          var b = raw.slice(2).replace(/-/g, '+').replace(/_/g, '/');
          while (b.length % 4) b += '=';
          var decoded = atob(b);
          if (/^https?:/.test(decoded)) return decoded;
        }
      }
    } catch (e) {}
    return href;
  }
  var rows = document.querySelectorAll('#b_results li.b_algo');
  if (!rows.length) rows = document.querySelectorAll('li.b_algo');
  for (var i = 0; i < rows.length && out.length < 15; i++) {
    var row = rows[i];
    var h2 = row.querySelector('h2, h3');
    var a = h2 ? (h2.querySelector('a') || (h2.closest ? h2.closest('a') : null)) : null;
    if (!a) a = row.querySelector('.b_algoheader a, a.tilk');
    if (!a) {
      var links = row.querySelectorAll('a[href]');
      for (var j = 0; j < links.length; j++) {
        if (!/^javascript:/i.test(links[j].getAttribute('href') || '')) { a = links[j]; break; }
      }
    }
    if (!a) continue;
    var title = (h2 ? (h2.innerText || h2.textContent || '') : '')
        .replace(/\s+/g, ' ').trim();
    if (!title) title = (a.innerText || a.textContent || '').replace(/\s+/g, ' ').trim();
    if (!title) continue;
    var line = (out.length + 1) + '. ' + title + '\n' + real(a.href);
    var sn = row.querySelector('.b_caption, .b_snippet');
    if (sn) {
      var snippet = (sn.innerText || sn.textContent || '').replace(/\s+/g, ' ').trim();
      if (snippet) line += '\n' + snippet;
    }
    out.push(line);
  }
  return out.join('\n\n');
})()"""

        // What a page holds, for a search that found no result list on it. Short keys keep it
        // cheap; the counts are the evidence that tells a redirect stub, a consent interstitial
        // and a result layout this build cannot read apart instead of blaming the query.
        const val SEARCH_SHAPE_JS =
                """(function(){
  var u = '', t = '', x = '', n = 0, a = 0, h = 0;
  try { u = location.href || ''; } catch (e) {}
  try { t = document.title || ''; } catch (e) {}
  try { x = document.body ? (document.body.innerText || '') : ''; } catch (e) {}
  x = x.replace(/\s+/g, ' ').trim();
  if (x.length > 300) x = x.slice(0, 300);
  try { var r = document.getElementById('b_results'); if (r) n = r.querySelectorAll('li').length; }
  catch (e) {}
  try { a = document.querySelectorAll('li.b_algo').length; } catch (e) {}
  try { h = document.querySelectorAll('h2 a').length; } catch (e) {}
  return {u: u, t: t, x: x, n: n, a: a, h: h};
})()"""

        const val LINKS_JS =
                """(function(){
  var out = [], seen = {};
  var anchors = document.querySelectorAll('a[href]');
  for (var i = 0; i < anchors.length && out.length < 40; i++) {
    var a = anchors[i];
    var href = a.href || '';
    if (!/^https?:/.test(href) || seen[href]) continue;
    var label = (a.innerText || a.textContent || '').replace(/\s+/g, ' ').trim();
    if (!label) continue;
    seen[href] = true;
    out.push((out.length + 1) + '. ' + label + '\n' + href);
  }
  return out.join('\n\n');
})()"""

        // Real selectors near a failed match: ids, links and fields whose address, name or text
        // shares the longest word of what the model wrote. Bounded, and only run on failure, so the
        // model can correct itself in one round instead of guessing a second time.
        const val NEARBY_JS =
                """function nearby(query) {
  var words = String(query).toLowerCase().split(/[^\w\-\u0080-\uffff]+/)
    .filter(function(w) { return w.length >= 3; })
    .sort(function(a, b) { return b.length - a.length; });
  var word = words.length ? words[0] : '';
  var out = [], nodes;
  try { nodes = document.querySelectorAll('[id], a[href], input, button, select, textarea, summary'); }
  catch (e) { nodes = []; }
  for (var i = 0; i < nodes.length && i < 400 && out.length < 5; i++) {
    var el = nodes[i];
    var tag = el.tagName.toLowerCase();
    var href = el.getAttribute('href') || '';
    var name = el.getAttribute('name') || '';
    var say = (el.innerText || '').replace(/\s+/g, ' ').trim();
    var hay = (el.id + ' ' + href + ' ' + name + ' ' + say).toLowerCase();
    if (word && hay.indexOf(word) < 0) continue;
    var s = el.id ? ('#' + el.id) : '';
    if (!s && href && !/^javascript:/i.test(href)) {
      s = tag + '[href="' + href.slice(0, 120).replace(/"/g, "'") + '"]';
    }
    if (!s && name) s = tag + '[name="' + name.slice(0, 80).replace(/"/g, "'") + '"]';
    if (!s) continue;
    if (out.indexOf(s) < 0) out.push(s);
  }
  return out;
}"""
    }
}
