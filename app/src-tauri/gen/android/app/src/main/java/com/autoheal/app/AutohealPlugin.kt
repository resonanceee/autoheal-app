package com.autoheal.app

import android.app.Activity
import android.app.AppOpsManager
import android.app.usage.NetworkStats
import android.app.usage.NetworkStatsManager
import android.app.usage.StorageStatsManager
import android.app.usage.UsageStatsManager
import android.bluetooth.BluetoothManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.os.StatFs
import android.os.SystemClock
import android.os.storage.StorageManager
import android.provider.Settings
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import java.net.Inet4Address
import java.net.InetSocketAddress
import java.net.ConnectException
import java.util.Locale
import java.util.concurrent.Callable
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import javax.net.ssl.HttpsURLConnection

/**
 * The phone side of Autoheal (crates/android calls these through `run_mobile_plugin`): reads the phone's state and
 * opens Android's own screens. Official intents first; the accessibility helper only for a recipe the user said yes to.
 * Commands run on the main thread, so anything slow goes to a worker thread and resolves from there.
 */
@TauriPlugin
class AutohealPlugin(private val activity: Activity) : Plugin(activity) {
    private val ctx: Context get() = activity.applicationContext
    private val pool = Executors.newCachedThreadPool()

    private fun background(invoke: Invoke, work: () -> JSObject) {
        pool.execute {
            try {
                invoke.resolve(work())
            } catch (e: Exception) {
                invoke.reject(e.toString())
            }
        }
    }

    // --- Network doctor ------------------------------------------------------------------------------------------

    @Command
    fun snapshot(invoke: Invoke) = background(invoke) { snapshot() }

    @Suppress("DEPRECATION")
    private fun snapshot(): JSObject {
        val cm = ctx.getSystemService(ConnectivityManager::class.java)
        val wm = ctx.getSystemService(WifiManager::class.java)
        val o = JSObject()
        o.put("helper", AutohealAccessibility.enabled(ctx))
        o.put("airplane", Settings.Global.getInt(ctx.contentResolver, Settings.Global.AIRPLANE_MODE_ON, 0) == 1)
        o.put("wifi_enabled", wm.isWifiEnabled)
        o.put("wifi_connected", cm.allNetworks.any { cm.getNetworkCapabilities(it)?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true })
        o.put("private_dns", Settings.Global.getString(ctx.contentResolver, "private_dns_mode") ?: "")
        o.put("private_dns_name", Settings.Global.getString(ctx.contentResolver, "private_dns_specifier") ?: "")
        val net = cm.activeNetwork ?: return o
        val caps = cm.getNetworkCapabilities(net) ?: return o
        val lp = cm.getLinkProperties(net)
        val transport = when {
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
            caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) -> "vpn"
            else -> "other"
        }
        o.put("transport", transport)
        o.put("vpn", caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN))
        o.put("validated", caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED))
        o.put("captive", caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_CAPTIVE_PORTAL))
        o.put("has_ip", lp?.linkAddresses?.any { it.address is Inet4Address || !it.address.isLinkLocalAddress } == true)
        if (Build.VERSION.SDK_INT >= 28 && lp?.privateDnsServerName != null) o.put("private_dns_name", lp.privateDnsServerName)
        val gw = lp?.routes?.firstOrNull { it.isDefaultRoute && it.gateway != null && !it.gateway!!.isAnyLocalAddress }?.gateway?.hostAddress
        if (gw != null) o.put("gateway", gw)
        if (transport == "wifi") o.put("rssi", wm.connectionInfo.rssi)
        // The slow checks in parallel, each bound to the default network: about 3 s at worst.
        val checks = mapOf<String, Callable<Boolean>>(
            "dns_ok" to Callable { net.getAllByName("www.google.com").isNotEmpty() },
            "ip_ok" to Callable { tcp(net, "1.1.1.1", 443) || tcp(net, "8.8.8.8", 53) },
            "https_ok" to Callable { https204(net) },
        ) + (if (gw != null && transport in setOf("wifi", "ethernet")) mapOf("gateway_ok" to Callable { gatewayAnswers(net, gw) }) else emptyMap())
        val futures = checks.mapValues { pool.submit(it.value) }
        for ((k, f) in futures) {
            o.put(k, try { f.get(4, TimeUnit.SECONDS) } catch (e: Exception) { false })
        }
        return o
    }

    private fun tcp(net: Network, host: String, port: Int, ms: Int = 2000): Boolean = try {
        net.socketFactory.createSocket().use { it.connect(InetSocketAddress(host, port), ms); true }
    } catch (e: Exception) {
        false
    }

    /** The router answers a ping, or at least refuses a connection (it is there). */
    private fun gatewayAnswers(net: Network, gw: String): Boolean {
        try {
            val p = ProcessBuilder("/system/bin/ping", "-c", "1", "-W", "1", gw).redirectErrorStream(true).start()
            if (p.waitFor(2, TimeUnit.SECONDS) && p.exitValue() == 0) return true
            p.destroy()
        } catch (_: Exception) {
        }
        for (port in listOf(53, 80, 443)) {
            try {
                net.socketFactory.createSocket().use { it.connect(InetSocketAddress(gw, port), 700) }
                return true
            } catch (e: ConnectException) {
                if (e.message?.contains("ECONNREFUSED") == true) return true
            } catch (_: Exception) {
            }
        }
        return false
    }

    private fun https204(net: Network): Boolean = try {
        val c = net.openConnection(java.net.URL("https://www.gstatic.com/generate_204")) as HttpsURLConnection
        c.connectTimeout = 3000
        c.readTimeout = 3000
        c.instanceFollowRedirects = false
        val code = c.responseCode
        c.disconnect()
        code == 204
    } catch (e: Exception) {
        false
    }

    // --- Battery and data hogs, storage --------------------------------------------------------------------------

    private fun usageGranted(): Boolean {
        val ops = ctx.getSystemService(AppOpsManager::class.java)
        @Suppress("DEPRECATION")
        val mode = ops.checkOpNoThrow(AppOpsManager.OPSTR_GET_USAGE_STATS, Process.myUid(), ctx.packageName)
        return if (mode == AppOpsManager.MODE_DEFAULT) {
            ctx.checkCallingOrSelfPermission(android.Manifest.permission.PACKAGE_USAGE_STATS) == PackageManager.PERMISSION_GRANTED
        } else mode == AppOpsManager.MODE_ALLOWED
    }

    /** Apps a person opens (they have a launcher entry), not this one. */
    private fun launchable(): List<String> {
        val pm = ctx.packageManager
        val main = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        return pm.queryIntentActivities(main, 0).map { it.activityInfo.packageName }.distinct().filter { it != ctx.packageName }
    }

    private fun label(pkg: String): String = try {
        val pm = ctx.packageManager
        pm.getApplicationLabel(pm.getApplicationInfo(pkg, 0)).toString()
    } catch (e: Exception) {
        pkg
    }

    /** A USB cable to a computer (the sticky USB_STATE broadcast): connected, and configured once the computer answered. */
    @Command
    fun usb(invoke: Invoke) = background(invoke) {
        val i = ctx.registerReceiver(null, android.content.IntentFilter("android.hardware.usb.action.USB_STATE"))
        JSObject().put("connected", i?.getBooleanExtra("connected", false) == true).put("configured", i?.getBooleanExtra("configured", false) == true) as JSObject
    }

    /** An app's name as the launcher shows it (Undo's result line). */
    @Command
    fun label(invoke: Invoke) = background(invoke) {
        JSObject().put("label", label(invoke.getArgs().getString("pkg", "") ?: "")) as JSObject
    }

    @Command
    fun usage(invoke: Invoke) = background(invoke) {
        val o = JSObject()
        o.put("granted", usageGranted())
        if (!usageGranted()) return@background o
        val end = System.currentTimeMillis()
        val start = end - 7L * 24 * 3600 * 1000
        val usm = ctx.getSystemService(UsageStatsManager::class.java)
        val stats = usm.queryAndAggregateUsageStats(start, end)
        val data = dataByUid(start, end)
        val pm = ctx.packageManager
        val apps = JSONArray()
        for (pkg in launchable()) {
            val s = stats[pkg]
            val fg = if (s == null) 0L else if (Build.VERSION.SDK_INT >= 29) maxOf(s.totalTimeVisible, s.totalTimeInForeground) else s.totalTimeInForeground
            val info = try { pm.getApplicationInfo(pkg, 0) } catch (e: Exception) { null }
            val uid = info?.uid ?: -1
            val a = JSObject()
            // Built in (preinstalled, also when updated): no uninstall; on ColorOS no battery page either.
            a.put("system", info != null && info.flags and android.content.pm.ApplicationInfo.FLAG_SYSTEM != 0)
            a.put("pkg", pkg)
            a.put("label", label(pkg))
            a.put("fg_ms", fg)
            data?.let { a.put("data_bytes", it[uid] ?: 0L) }
            if (fg > 0 || (data?.get(uid) ?: 0L) > 0) apps.put(a)
        }
        o.put("apps", apps)
        o
    }

    /** Bytes per app uid over Wi-Fi and mobile (null: not readable on this phone). */
    @Suppress("DEPRECATION")
    private fun dataByUid(start: Long, end: Long): Map<Int, Long>? = try {
        val nsm = ctx.getSystemService(NetworkStatsManager::class.java)
        val out = mutableMapOf<Int, Long>()
        for (type in listOf(ConnectivityManager.TYPE_WIFI, ConnectivityManager.TYPE_MOBILE)) {
            val stats = try { nsm.querySummary(type, null, start, end) } catch (e: Exception) { continue }
            val b = NetworkStats.Bucket()
            while (stats.hasNextBucket()) {
                stats.getNextBucket(b)
                out[b.uid] = (out[b.uid] ?: 0L) + b.rxBytes + b.txBytes
            }
            stats.close()
        }
        out
    } catch (e: Exception) {
        null
    }

    @Command
    fun storage(invoke: Invoke) = background(invoke) {
        val o = JSObject()
        val ssm = ctx.getSystemService(StorageStatsManager::class.java)
        try {
            o.put("total", ssm.getTotalBytes(StorageManager.UUID_DEFAULT))
            o.put("free", ssm.getFreeBytes(StorageManager.UUID_DEFAULT))
        } catch (e: Exception) {
            val fs = StatFs(Environment.getDataDirectory().path)
            o.put("total", fs.totalBytes)
            o.put("free", fs.availableBytes)
        }
        if (usageGranted()) {
            val apps = JSONArray()
            for (pkg in launchable()) {
                try {
                    val s = ssm.queryStatsForPackage(StorageManager.UUID_DEFAULT, pkg, Process.myUserHandle())
                    val a = JSObject()
                    a.put("pkg", pkg)
                    a.put("label", label(pkg))
                    a.put("size_bytes", s.appBytes + s.dataBytes + s.cacheBytes)
                    apps.put(a)
                } catch (_: Exception) {
                }
            }
            o.put("apps", apps)
        }
        o
    }

    // --- Android's own screens -----------------------------------------------------------------------------------

    /** The intents for `target`, best first: a later one when the earlier has no screen on this phone. */
    private fun intentsFor(target: String, pkg: String?): List<Intent> {
        val self = Uri.parse("package:${ctx.packageName}")
        val p = pkg?.let { Uri.parse("package:$it") }
        val panel = Build.VERSION.SDK_INT >= 29
        return when (target) {
            "wifi_panel" -> listOfNotNull(if (panel) Intent(Settings.Panel.ACTION_WIFI) else null, Intent(Settings.ACTION_WIFI_SETTINGS))
            "internet_panel" -> listOfNotNull(if (panel) Intent(Settings.Panel.ACTION_INTERNET_CONNECTIVITY) else null, Intent(Settings.ACTION_WIRELESS_SETTINGS))
            "wifi_settings" -> listOf(Intent(Settings.ACTION_WIFI_SETTINGS))
            "bluetooth_settings" -> listOf(Intent(Settings.ACTION_BLUETOOTH_SETTINGS))
            "usage_access" -> listOf(Intent(Settings.ACTION_USAGE_ACCESS_SETTINGS, self), Intent(Settings.ACTION_USAGE_ACCESS_SETTINGS))
            "accessibility" -> listOf(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
            "app_info" -> listOf(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, self))
            "app_details" -> listOf(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, p))
            "uninstall" -> listOf(Intent(Intent.ACTION_DELETE, p))
            "manage_storage" -> listOfNotNull(
                if (Build.VERSION.SDK_INT >= 25) Intent(StorageManager.ACTION_MANAGE_STORAGE) else null,
                Intent(Settings.ACTION_INTERNAL_STORAGE_SETTINGS),
            )
            else -> emptyList()
        }
    }

    /** Opens the first of `target`'s screens this phone has; false: none. From a recipe it is a new task. */
    private fun startScreen(target: String, pkg: String?, newTask: Boolean): Boolean {
        for (i in intentsFor(target, pkg)) {
            try {
                // A recipe's screen starts fresh: an old Settings page left in the back stack (another app's) never shows.
                if (newTask) i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
                if (newTask) ctx.startActivity(i) else activity.startActivity(i)
                return true
            } catch (_: ActivityNotFoundException) {
            } catch (_: SecurityException) {
            }
        }
        return false
    }

    @Command
    fun open(invoke: Invoke) {
        val args = invoke.getArgs()
        val target = args.getString("target", "") ?: ""
        val pkg = args.getString("pkg", null)
        activity.runOnUiThread {
            if (startScreen(target, pkg, false)) invoke.resolve(JSObject().put("opened", target) as JSObject)
            else invoke.reject("no screen for $target")
        }
    }

    // --- "Do it for me" -----------------------------------------------------------------------------------------

    private fun prop(name: String): String = try {
        ProcessBuilder("/system/bin/getprop", name).start().inputStream.bufferedReader().readText().trim()
    } catch (e: Exception) {
        ""
    }

    /** The brand's Android skin from its system properties ("" on AOSP / Pixel). */
    private fun skin(): String {
        val oneui = prop("ro.build.version.oneui")
        return when {
            oneui.isNotEmpty() -> "oneui $oneui"
            prop("ro.mi.os.version.name").isNotEmpty() -> "hyperos ${prop("ro.mi.os.version.name")}"
            prop("ro.miui.ui.version.name").isNotEmpty() -> "miui ${prop("ro.miui.ui.version.name")}"
            prop("ro.build.version.oplusrom").isNotEmpty() -> "coloros ${prop("ro.build.version.oplusrom")}"
            prop("ro.build.version.opporom").isNotEmpty() -> "coloros ${prop("ro.build.version.opporom")}"
            prop("ro.build.version.emui").isNotEmpty() -> "emui ${prop("ro.build.version.emui")}"
            prop("ro.build.version.magic").isNotEmpty() -> "magicos ${prop("ro.build.version.magic")}"
            else -> ""
        }
    }

    private fun device() = Device(Build.MANUFACTURER, Build.BRAND, Build.MODEL, Build.VERSION.SDK_INT, skin(), Locale.getDefault().language)

    private fun deviceJson(d: Device): JSObject {
        val o = JSObject()
        o.put("manufacturer", d.manufacturer)
        o.put("brand", d.brand)
        o.put("model", d.model)
        o.put("release", Build.VERSION.RELEASE)
        o.put("sdk", d.sdk)
        o.put("skin", d.skin)
        o.put("lang", d.lang)
        return o
    }

    @Command
    fun device(invoke: Invoke) = background(invoke) {
        val o = deviceJson(device())
        o.put("helper", AutohealAccessibility.enabled(ctx))
        o.put("usage", usageGranted())
        // Android 13+ hides accessibility and usage access of an app installed outside a store behind "Allow
        // restricted settings" (App info, three dots) until the user allows it.
        val installer = try {
            if (Build.VERSION.SDK_INT >= 30) ctx.packageManager.getInstallSourceInfo(ctx.packageName).installingPackageName
            else @Suppress("DEPRECATION") ctx.packageManager.getInstallerPackageName(ctx.packageName)
        } catch (e: Exception) {
            null
        }
        o.put("restricted", Build.VERSION.SDK_INT >= 33 && installer != "com.android.vending")
        o
    }

    /** The platform's own answer to "did it work?" for a recipe's `verify`. */
    private fun verify(what: String): Boolean = when (what) {
        "wifi_enabled" -> ctx.getSystemService(WifiManager::class.java).isWifiEnabled
        "bluetooth_enabled" -> try { ctx.getSystemService(BluetoothManager::class.java)?.adapter?.isEnabled == true } catch (e: SecurityException) { false }
        // "steps": read back on the screen by the steps themselves (Recipes.kt); never "already" before they ran.
        else -> false
    }

    private fun variants(): List<Variant> {
        val am = ctx.assets
        return am.list("recipes").orEmpty().filter { it.endsWith(".json") }.mapNotNull { f ->
            try { Recipes.parse(am.open("recipes/$f").bufferedReader().readText()) } catch (e: Exception) { null }
        }
    }

    /**
     * Runs recipe `id` with the helper and answers `{recipe, variant, verified, failed_step?, step_kind?, reason?,
     * device}`. `verified` is the platform's check after the steps, polled a few seconds; the steps' own success is
     * never taken for it. Brings Autoheal back to the front when done.
     */
    @Command
    fun recipe(invoke: Invoke) {
        val id = invoke.getArgs().getString("id", "") ?: ""
        // The app the recipe is about (app_details), for per-app recipes such as restrict_background.
        val pkg = invoke.getArgs().getString("pkg", null)
        background(invoke) {
            val d = device()
            val out = JSObject()
            out.put("recipe", id)
            out.put("device", deviceJson(d))
            val v = Recipes.pick(variants(), id, d)
            val helper = AutohealAccessibility.instance
            when {
                v == null -> out.put("reason", "no_recipe")
                verify(v.verify) -> out.put("verified", true).put("variant", v.variant).put("reason", "already")
                helper == null || !AutohealAccessibility.enabled(ctx) -> out.put("reason", "no_service").put("variant", v.variant)
                else -> {
                    out.put("variant", v.variant)
                    val stop = helper.run(v, d.lang, pkg?.let { label(it) }) { target -> startScreen(target, pkg, true) }
                    if (stop != null) out.put("failed_step", stop.index).put("step_kind", stop.kind).put("reason", stop.reason)
                    val end = SystemClock.uptimeMillis() + 6000
                    var ok = if (v.verify == "steps") stop == null else verify(v.verify)
                    while (!ok && v.verify != "steps" && SystemClock.uptimeMillis() < end) {
                        SystemClock.sleep(300)
                        ok = verify(v.verify)
                    }
                    out.put("verified", ok)
                    if (!ok && stop == null) out.put("reason", "not_verified")
                    // Back to Autoheal, which waits for this answer.
                    Handler(Looper.getMainLooper()).post {
                        ctx.startActivity(Intent(ctx, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT))
                    }
                }
            }
            if (!out.has("verified")) out.put("verified", false)
            android.util.Log.i("Autoheal", "recipe $out")
            out
        }
    }
}
