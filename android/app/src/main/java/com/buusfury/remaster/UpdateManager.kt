package com.buusfury.remaster

import android.content.Context
import android.content.Intent
import androidx.core.content.FileProvider
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

data class AvailableUpdate(
    val version: String,
    val downloadUrl: String,
    val sha256: String,
    val sizeBytes: Long,
)

object UpdateManager {
    private const val MANIFEST_URL =
        "https://github.com/4cecoder/logmmo/releases/latest/download/latest.json"

    fun checkForUpdate(currentVersion: String = BuildConfig.VERSION_NAME): AvailableUpdate? {
        val conn = (URL(MANIFEST_URL).openConnection() as HttpURLConnection).apply {
            connectTimeout = 5000
            readTimeout = 5000
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", "LogMMO-Android/$currentVersion")
        }
        return try {
            if (conn.responseCode !in 200..299) return null
            val body = conn.inputStream.bufferedReader().use { it.readText() }
            val json = JSONObject(body)
            val remoteVersion = json.optString("version", "").trim()
            if (remoteVersion.isEmpty() || !isNewerSemVer(currentVersion, remoteVersion)) {
                return null
            }
            val platforms = json.optJSONObject("platforms") ?: return null
            val androidObj = platforms.optJSONObject("android_arm64") ?: return null
            val url = androidObj.optString("url", "")
            val sha = androidObj.optString("sha256", "").lowercase()
            if (url.isEmpty() || sha.length != 64) return null
            AvailableUpdate(
                version = remoteVersion,
                downloadUrl = url,
                sha256 = sha,
                sizeBytes = androidObj.optLong("size_bytes", 0L),
            )
        } finally {
            conn.disconnect()
        }
    }

    fun cachedVerifiedApk(context: Context, update: AvailableUpdate): File? {
        val dir = File(context.cacheDir, "updates")
        val target = File(dir, "LogMMO-${update.version}.apk")
        if (!target.isFile) return null
        return if (sha256OfFile(target).equals(update.sha256, ignoreCase = true)) {
            target
        } else {
            target.delete()
            null
        }
    }

    private fun sha256OfFile(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        val buf = ByteArray(64 * 1024)
        file.inputStream().use { input ->
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                digest.update(buf, 0, n)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    fun downloadAndVerifyApk(
        context: Context,
        update: AvailableUpdate,
        onProgress: (Float) -> Unit,
    ): File {
        val dir = File(context.cacheDir, "updates").apply { mkdirs() }
        val target = File(dir, "LogMMO-${update.version}.apk")
        val tmp = File(dir, "LogMMO-${update.version}.apk.part")

        dir.listFiles()?.forEach { existing ->
            if (existing.name != target.name && existing.name != tmp.name) {
                existing.delete()
            }
        }

        cachedVerifiedApk(context, update)?.let { cached ->
            onProgress(1f)
            return cached
        }

        if (tmp.exists()) tmp.delete()

        val conn = (URL(update.downloadUrl).openConnection() as HttpURLConnection).apply {
            connectTimeout = 10000
            readTimeout = 30000
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", "LogMMO-Android/${BuildConfig.VERSION_NAME}")
        }
        try {
            if (conn.responseCode !in 200..299) {
                error("Download failed with HTTP ${conn.responseCode}")
            }
            val total = conn.contentLengthLong.takeIf { it > 0 } ?: update.sizeBytes.coerceAtLeast(1L)
            val digest = MessageDigest.getInstance("SHA-256")
            var downloaded = 0L
            val buf = ByteArray(64 * 1024)
            conn.inputStream.use { input ->
                FileOutputStream(tmp).use { output ->
                    while (true) {
                        val n = input.read(buf)
                        if (n <= 0) break
                        output.write(buf, 0, n)
                        digest.update(buf, 0, n)
                        downloaded += n
                        onProgress((downloaded.toFloat() / total.toFloat()).coerceIn(0f, 1f))
                    }
                }
            }
            val actualSha = digest.digest().joinToString("") { "%02x".format(it) }
            if (actualSha != update.sha256.lowercase()) {
                tmp.delete()
                error("SHA-256 mismatch: expected ${update.sha256.take(12)}, got ${actualSha.take(12)}")
            }
            if (target.exists()) target.delete()
            if (!tmp.renameTo(target)) {
                error("Could not finalize downloaded APK")
            }
            return target
        } finally {
            conn.disconnect()
        }
    }

    fun buildInstallIntent(context: Context, apkFile: File): Intent {
        val uri = FileProvider.getUriForFile(
            context,
            "${context.packageName}.fileprovider",
            apkFile,
        )
        return Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
    }

    internal fun isNewerSemVer(current: String, candidate: String): Boolean {
        val a = parseSemVer(current) ?: return false
        val b = parseSemVer(candidate) ?: return false
        return compareSemVer(b, a) > 0
    }

    private data class SemVer(val major: Int, val minor: Int, val patch: Int, val pre: String?)

    private fun parseSemVer(raw: String): SemVer? {
        val clean = raw.trim().removePrefix("v")
        val parts = clean.split("-", limit = 2)
        val nums = parts[0].split(".")
        if (nums.size != 3) return null
        val major = nums[0].toIntOrNull() ?: return null
        val minor = nums[1].toIntOrNull() ?: return null
        val patch = nums[2].toIntOrNull() ?: return null
        return SemVer(major, minor, patch, parts.getOrNull(1))
    }

    private fun compareSemVer(a: SemVer, b: SemVer): Int {
        if (a.major != b.major) return a.major.compareTo(b.major)
        if (a.minor != b.minor) return a.minor.compareTo(b.minor)
        if (a.patch != b.patch) return a.patch.compareTo(b.patch)
        return when {
            a.pre == null && b.pre == null -> 0
            a.pre == null -> 1
            b.pre == null -> -1
            else -> comparePre(a.pre, b.pre)
        }
    }

    private fun comparePre(a: String, b: String): Int {
        val pa = a.split(".")
        val pb = b.split(".")
        val n = minOf(pa.size, pb.size)
        for (i in 0 until n) {
            val na = pa[i].toIntOrNull()
            val nb = pb[i].toIntOrNull()
            val cmp = if (na != null && nb != null) na.compareTo(nb) else pa[i].compareTo(pb[i])
            if (cmp != 0) return cmp
        }
        return pa.size.compareTo(pb.size)
    }
}
