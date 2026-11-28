package com.buusfury.remaster

import android.content.Context
import android.os.Build
import org.json.JSONArray
import java.io.File
import java.io.PrintWriter
import java.io.StringWriter
import java.net.HttpURLConnection
import java.net.URL

/**
 * Lightweight 1st-party Crashlytics for LogMMO Android (zero third-party trackers).
 * Captures uncaught JVM exceptions to `pending_crash.json` and flushes them on next boot
 * directly into our SpacetimeDB bug triage pipeline via the hidden Netlify Edge Gateway.
 */
object CrashReporter {
    private const val CRASH_FILE = "pending_crash.json"
    private const val GATEWAY_URL =
        "https://logmmo-gw.seridian.dev/v1/database/logmmo/call/submit_bug_report"

    @Volatile
    private var installed = false

    fun installAndFlush(context: Context) {
        val appCtx = context.applicationContext
        flushPendingCrash(appCtx)
        if (installed) return
        installed = true

        val prev = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, throwable ->
            runCatching {
                val sw = StringWriter()
                throwable.printStackTrace(PrintWriter(sw))
                val summary = "[CRASH:${thread.name}] ${throwable.javaClass.simpleName}: ${throwable.message ?: ""} | ${sw.toString().take(360)}"
                val payload = JSONArray().apply {
                    put("CRASH-${System.currentTimeMillis() / 1000}")
                    put("BUG")
                    put(summary.take(490))
                    put("${Build.MANUFACTURER} ${Build.MODEL} (Android ${Build.VERSION.RELEASE})")
                    put(BuildConfig.VERSION_NAME)
                    put(-1)
                    put("CRASH")
                }.toString()
                File(appCtx.filesDir, CRASH_FILE).writeText(payload)
            }
            prev?.uncaughtException(thread, throwable)
        }
    }

    private fun flushPendingCrash(context: Context) {
        val file = File(context.filesDir, CRASH_FILE)
        if (!file.isFile) return
        val body = runCatching { file.readText() }.getOrNull().orEmpty()
        if (body.isBlank()) {
            file.delete()
            return
        }
        Thread {
            runCatching {
                val conn = (URL(GATEWAY_URL).openConnection() as HttpURLConnection).apply {
                    requestMethod = "POST"
                    connectTimeout = 5000
                    readTimeout = 5000
                    doOutput = true
                    setRequestProperty("Content-Type", "application/json")
                }
                conn.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
                if (conn.responseCode in 200..299) {
                    file.delete()
                }
                conn.disconnect()
            }
        }.start()
    }
}
