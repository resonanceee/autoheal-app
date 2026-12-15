package com.autoheal.app

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.content.Context
import android.graphics.Path
import android.graphics.Rect
import android.util.Log
import android.view.accessibility.AccessibilityWindowInfo
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import android.os.Build
import android.os.SystemClock
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityManager
import android.view.accessibility.AccessibilityNodeInfo
import android.accessibilityservice.AccessibilityServiceInfo

/**
 * The "do it for me" helper: runs a recipe's steps on Android's own Settings screens, only when the user said yes in
 * Autoheal. Nodes are found by meaning (resource id, the label in the phone's language, a checkable role), never by
 * screen position. It reacts to no events: it only reads the screen while a recipe runs.
 */
class AutohealAccessibility : AccessibilityService() {
    companion object {
        @Volatile
        var instance: AutohealAccessibility? = null

        /** The user switched the helper on (Settings > Accessibility). */
        fun enabled(ctx: Context): Boolean {
            val am = ctx.getSystemService(AccessibilityManager::class.java) ?: return false
            return am.getEnabledAccessibilityServiceList(AccessibilityServiceInfo.FEEDBACK_ALL_MASK)
                .any { it.resolveInfo.serviceInfo.packageName == ctx.packageName }
        }
    }

    override fun onServiceConnected() {
        // Also at run time: some Android versions take the XML flags only after the service is rebound.
        serviceInfo = serviceInfo.apply {
            flags = flags or AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS or AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS or
                AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
        }
        instance = this
    }

    override fun onUnbind(intent: android.content.Intent?): Boolean {
        instance = null
        return super.onUnbind(intent)
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}

    override fun onInterrupt() {}

    /** Why a step stopped: (step index, kind, reason); null: every step ran. Call off the main thread. */
    data class Stop(val index: Int, val kind: String, val reason: String)

    /**
     * `app`: the label of the app a per-app recipe is about; after opening, its page must show that name, or the
     * recipe stops ("wrong_screen") before touching anything: a switch on another app's page is never operated.
     */
    fun run(v: Variant, lang: String, app: String? = null, open: (String) -> Boolean): Stop? {
        for ((i, s) in v.steps.withIndex()) {
            val ok = when (s.kind) {
                "open" -> when {
                    !open(s.target) -> return Stop(i, s.kind, "no_screen")
                    !waitForOtherApp(s.timeoutMs) -> false
                    app != null && find(Selector(emptyList(), mapOf("*" to listOf(app)), "any", false), lang, s.timeoutMs) == null -> return Stop(i, s.kind, "wrong_screen")
                    else -> true
                }
                // Tidying up after the switch was read back: a refused Back never fails what was done.
                "back" -> { performGlobalAction(GLOBAL_ACTION_BACK); SystemClock.sleep(400); true }
                "toggle", "select", "click", "check" -> {
                    val node = find(s.selector!!, lang, s.timeoutMs) ?: if (s.optional) continue else return Stop(i, s.kind, "not_found")
                    when (s.kind) {
                        // The switch read again after everything (a confirmation dialog may undo a tap): never a click.
                        "check" -> if (settled { node.refresh(); checked(node) == s.want }) true else return Stop(i, s.kind, "not_verified")
                        "toggle" -> toggle(node, s.want)
                        // A radio or an option: on once clicked, read back (checked, or selected for list items).
                        "select" -> checked(node) || node.isSelected || (click(node) && settled { node.refresh(); checked(node) || node.isSelected })
                        else -> click(node)
                    }
                }
                else -> return Stop(i, s.kind, "unknown_step")
            }
            if (!ok) return Stop(i, s.kind, if (s.kind == "open") "no_window" else "click_failed")
        }
        return null
    }

    /** After an intent: the Settings window is in front (another package than ours). */
    private fun waitForOtherApp(timeout: Long): Boolean {
        val end = SystemClock.uptimeMillis() + timeout
        while (SystemClock.uptimeMillis() < end) {
            if (roots().isNotEmpty()) return true
            SystemClock.sleep(150)
        }
        return false
    }

    /** The screens to search: every app window but Autoheal's (the active one is not always the one in front). */
    private fun roots(): List<AccessibilityNodeInfo> {
        val all = windows.filter { it.type == AccessibilityWindowInfo.TYPE_APPLICATION }.mapNotNull { it.root } + listOfNotNull(rootInActiveWindow)
        return all.filter { it.packageName?.toString() != packageName }.distinctBy { it.windowId }
    }

    private fun find(sel: Selector, lang: String, timeout: Long): AccessibilityNodeInfo? {
        val end = SystemClock.uptimeMillis() + timeout
        var scrolls = 0
        while (SystemClock.uptimeMillis() < end) {
            // Fresh nodes each time: a row Settings adds after it opens is missing from the cached copy otherwise.
            if (Build.VERSION.SDK_INT >= 33) clearCache()
            for (root in roots()) {
                match(root, sel, lang)?.let { return it }
                if (sel.scroll && scrolls < 6 && scrollable(root)?.performAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD) == true) {
                    scrolls++
                }
            }
            SystemClock.sleep(200)
        }
        // For the report and for writing a recipe for a new phone: what the screen offered instead.
        roots().forEach { Log.i("Autoheal", "not found on ${it.packageName}:\n" + outline(it, 0).take(60).joinToString("\n")) }
        return null
    }

    private fun outline(n: AccessibilityNodeInfo, depth: Int): List<String> {
        val me = "${"  ".repeat(depth)}${n.className?.toString()?.substringAfterLast('.')} id=${n.viewIdResourceName} text=${n.text} desc=${n.contentDescription} checkable=${n.isCheckable} visible=${n.isVisibleToUser}"
        return listOf(me) + (0 until n.childCount).flatMap { i -> n.getChild(i)?.let { outline(it, depth + 1) }.orEmpty() }
    }

    /** The label in the phone's language first (exact text or description, dashes and case ignored), then the ids. */
    private fun match(root: AccessibilityNodeInfo, sel: Selector, lang: String): AccessibilityNodeInfo? {
        // ColorOS writes some labels with a no-break space ("приоритетное\u00a0выполнение").
        fun norm(s: CharSequence?) = s?.toString()?.replace('‑', '-')?.replace('‐', '-')?.replace('\u00a0', ' ')?.trim()?.lowercase() ?: ""
        for (label in sel.labels(lang)) {
            val want = norm(label)
            val hits = root.findAccessibilityNodeInfosByText(label).filter { norm(it.text) == want || norm(it.contentDescription) == want }
            for (h in hits) {
                val target = if (sel.role == "switch") switchNear(h) else h
                if (target != null && target.isVisibleToUser) return target
            }
        }
        for (id in sel.ids) {
            for (n in root.findAccessibilityNodeInfosByViewId(id)) {
                val target = if (sel.role == "switch") switchNear(n) else n
                if (target != null && target.isVisibleToUser) return target
            }
        }
        return null
    }

    /** The checkable node of a label's row: the node itself, else within its parent, grandparent, great-grandparent. */
    private fun switchNear(n: AccessibilityNodeInfo): AccessibilityNodeInfo? {
        if (n.isCheckable) return n
        var p: AccessibilityNodeInfo? = n.parent
        repeat(3) {
            val row = p ?: return null
            checkableIn(row)?.let { return it }
            p = row.parent
        }
        return null
    }

    private fun checkableIn(n: AccessibilityNodeInfo): AccessibilityNodeInfo? {
        if (n.isCheckable) return n
        for (i in 0 until n.childCount) {
            val c = n.getChild(i) ?: continue
            checkableIn(c)?.let { return it }
        }
        return null
    }

    private fun scrollable(n: AccessibilityNodeInfo): AccessibilityNodeInfo? {
        if (n.isScrollable) return n
        for (i in 0 until n.childCount) {
            val c = n.getChild(i) ?: continue
            scrollable(c)?.let { return it }
        }
        return null
    }

    @Suppress("DEPRECATION")
    private fun checked(n: AccessibilityNodeInfo): Boolean =
        if (Build.VERSION.SDK_INT >= 36) n.checked == AccessibilityNodeInfo.CHECKED_STATE_TRUE else n.isChecked

    private fun toggle(n: AccessibilityNodeInfo, want: Boolean): Boolean {
        if (checked(n) == want) return true
        // The click only: a phone may ask first (ColorOS before allowing background activity), so the state is read
        // back by the recipe's "check" step or its platform check, after any confirmation.
        return click(n).also { if (it) settled { n.refresh(); checked(n) == want } }
    }

    /** `done` within two seconds, polled. */
    private fun settled(done: () -> Boolean): Boolean {
        val end = SystemClock.uptimeMillis() + 2000
        while (SystemClock.uptimeMillis() < end) {
            if (done()) return true
            SystemClock.sleep(150)
        }
        return false
    }

    /**
     * Clicks the node, or the nearest row around it that offers a click. Some Settings rows (Android 16's Wi-Fi row on
     * the Internet page) offer none on any node: then a tap on the found node's own bounds, the same as a finger.
     */
    private fun click(n: AccessibilityNodeInfo): Boolean {
        var c: AccessibilityNodeInfo? = n
        while (c != null) {
            val offers = c.isClickable || c.actionList.any { it.id == AccessibilityNodeInfo.ACTION_CLICK }
            if (offers && c.isEnabled && c.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return true
            c = c.parent
        }
        return tap(n)
    }

    private fun tap(n: AccessibilityNodeInfo): Boolean {
        val r = Rect().also { n.getBoundsInScreen(it) }
        if (r.isEmpty) return false
        val path = Path().apply { moveTo(r.exactCenterX(), r.exactCenterY()) }
        val done = CountDownLatch(1)
        var ok = false
        val sent = dispatchGesture(
            GestureDescription.Builder().addStroke(GestureDescription.StrokeDescription(path, 0, 60)).build(),
            object : GestureResultCallback() {
                override fun onCompleted(g: GestureDescription?) { ok = true; done.countDown() }
                override fun onCancelled(g: GestureDescription?) { done.countDown() }
            },
            null,
        )
        return sent && done.await(2, TimeUnit.SECONDS) && ok
    }
}
