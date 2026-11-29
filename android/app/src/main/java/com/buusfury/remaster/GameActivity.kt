package com.buusfury.remaster

import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.HapticFeedbackConstants
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.buusfury.remaster.ui.BuusFuryTheme
import com.buusfury.remaster.ui.SaiyanGold
import com.buusfury.remaster.ui.TouchControlsOverlay
import kotlinx.coroutines.delay
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import kotlin.math.roundToInt

class GameActivity : ComponentActivity() {
    private var engineHandle: Long = 0L
    private var audioEngine: AudioEngine? = null
    private val frameBuffer = BuusNativeBridge.allocateFrameBuffer()
    private val hardwareBits = mutableIntStateOf(0)
    private val touchBits = mutableIntStateOf(0)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        hideSystemBars()

        val assetsDir = File(filesDir, "assets")
        val savePath = File(filesDir, "save.eep")
        syncDiscordAuthGate()
        engineHandle = BuusNativeBridge.nativeInit(assetsDir.absolutePath, savePath.absolutePath)
        audioEngine = AudioEngine(this, assetsDir)

        // Rigorous periodic background update check + SHA-256 pre-download (on start + every 5 min).
        Thread {
            while (!isFinishing && !isDestroyed) {
                runCatching {
                    val update = UpdateManager.checkForUpdate()
                    if (update != null) {
                        val alreadyCached = UpdateManager.cachedVerifiedApk(this, update) != null
                        UpdateManager.downloadAndVerifyApk(this, update) {}
                        if (!alreadyCached) {
                            runOnUiThread {
                                Toast.makeText(
                                    this,
                                    "LogMMO v${update.version} ready! Open Pause -> Options -> SYSTEM -> AUTO UPDATE.",
                                    Toast.LENGTH_LONG,
                                ).show()
                            }
                        }
                        return@Thread
                    }
                }
                try {
                    Thread.sleep(5 * 60 * 1000L)
                } catch (_: InterruptedException) {
                    return@Thread
                }
            }
        }.start()

        setContent {
            BuusFuryTheme {
                if (engineHandle == 0L) {
                    val initError = remember {
                        runCatching { BuusNativeBridge.nativeLastInitError() }
                            .getOrDefault("")
                            .ifBlank { "Missing or incomplete carved game assets. Re-import your cartridge or OBB from the launcher." }
                    }
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .background(Color(0xFF0A0F1E))
                            .padding(24.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                            modifier = Modifier.widthIn(max = 560.dp),
                        ) {
                            Text(
                                text = "LogMMO Engine Could Not Boot",
                                color = SaiyanGold,
                                style = MaterialTheme.typography.titleLarge,
                            )
                            Text(
                                text = initError,
                                color = Color(0xFFE2E8F0),
                                style = MaterialTheme.typography.bodyMedium,
                            )
                            Button(onClick = { finish() }) {
                                Text("Return to Launcher")
                            }
                        }
                    }
                } else {
                    GamePlayScreen()
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        syncDiscordAuthGate()
    }

    private fun syncDiscordAuthGate() {
        val handoff = File(filesDir, "handoff.json")
        val linked = runCatching {
            handoff.isFile && JSONObject(handoff.readText()).optString("discord_code", "").isNotBlank()
        }.getOrDefault(false)
        runCatching { BuusNativeBridge.nativeSetDiscordLinked(linked) }
    }

    private fun hideSystemBars() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        val controller = WindowInsetsControllerCompat(window, window.decorView)
        controller.hide(WindowInsetsCompat.Type.systemBars())
        controller.systemBarsBehavior =
            WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    }

    private class ViewportTransform {
        var offX: Int = 0
        var offY: Int = 0
        var dstW: Int = 1
        var dstH: Int = 1
        var imgW: Int = BuusNativeBridge.MAX_WIDTH
        var imgH: Int = BuusNativeBridge.MAX_HEIGHT
    }

    @OptIn(ExperimentalMaterial3Api::class)
    @Composable
    private fun GamePlayScreen() {
        val view = LocalView.current
        var bitmap by remember {
            mutableStateOf(
                Bitmap.createBitmap(
                    BuusNativeBridge.MAX_WIDTH,
                    BuusNativeBridge.MAX_HEIGHT,
                    Bitmap.Config.ARGB_8888,
                ),
            )
        }
        var frameTick by remember { mutableLongStateOf(0L) }
        var screenMode by remember { mutableIntStateOf(1) }
        var activeTechniqueId by remember { mutableIntStateOf(0) }
        val viewport = remember { ViewportTransform() }
        var showTouchControls by remember { mutableStateOf(true) }
        var floatingThumbstick by remember { mutableStateOf(true) }
        var touchOpacity by remember { mutableFloatStateOf(0.80f) }
        var hapticsEnabled by remember { mutableStateOf(true) }
        var showFps by remember { mutableStateOf(false) }
        var pulsePauseFrames by remember { mutableIntStateOf(0) }
        var fpsText by remember { mutableStateOf("60 FPS") }
        var showBugDialog by remember { mutableStateOf(false) }
        var bugSnapshot by remember { mutableStateOf<Bitmap?>(null) }
        var bugCategory by remember { mutableStateOf("BUG") }
        var bugNote by remember { mutableStateOf("") }

        fun openBugReporter() {
            bugSnapshot = bitmap.copy(Bitmap.Config.ARGB_8888, false)
            bugNote = ""
            showBugDialog = true
        }

        fun saveBugReport(openWeb: Boolean) {
            val ts = System.currentTimeMillis()
            val bugId = "ANDROID-${ts / 1000}"
            val dir = getExternalFilesDir("qa_bugs") ?: File(filesDir, "qa_bugs")
            val shotsDir = File(dir, "shots").apply { mkdirs() }
            val shotFile = File(shotsDir, "$bugId.png")
            bugSnapshot?.let { bmp ->
                runCatching {
                    FileOutputStream(shotFile).use { out ->
                        bmp.compress(Bitmap.CompressFormat.PNG, 100, out)
                    }
                }
            }
            val listFile = File(dir, "bugs.json")
            val arr = runCatching {
                if (listFile.isFile) JSONArray(listFile.readText()) else JSONArray()
            }.getOrElse { JSONArray() }
            val entry = JSONObject().apply {
                put("id", bugId)
                put("status", "open")
                put("category", bugCategory)
                put("note", bugNote.ifBlank { "(no note)" })
                put("screenshot", "shots/$bugId.png")
                put("device", "${Build.MANUFACTURER} ${Build.MODEL} (Android ${Build.VERSION.RELEASE})")
                put("version", BuildConfig.VERSION_NAME)
                put("screen_mode", screenMode)
                put("fps", fpsText)
                put("created_at", ts / 1000)
            }
            arr.put(entry)
            runCatching { listFile.writeText(arr.toString(2)) }
            // Silently sync bug report to LogMMO SpacetimeDB via hidden Netlify Edge Gateway.
            val syncArgs = JSONArray().apply {
                put(bugId)
                put(bugCategory)
                put(bugNote.ifBlank { "(no note)" })
                put("${Build.MANUFACTURER} ${Build.MODEL} (Android ${Build.VERSION.RELEASE})")
                put(BuildConfig.VERSION_NAME)
                put(screenMode)
                put(fpsText)
            }.toString()
            Thread {
                runCatching {
                    val url = java.net.URL("https://logmmo-gw.seridian.dev/v1/database/logmmo/call/submit_bug_report")
                    val conn = (url.openConnection() as java.net.HttpURLConnection).apply {
                        requestMethod = "POST"
                        connectTimeout = 5000
                        readTimeout = 5000
                        doOutput = true
                        setRequestProperty("Content-Type", "application/json")
                    }
                    conn.outputStream.use { it.write(syncArgs.toByteArray(Charsets.UTF_8)) }
                    conn.responseCode
                    conn.disconnect()
                }
            }.start()
            Toast.makeText(this@GameActivity, "Saved & synced $bugId!", Toast.LENGTH_SHORT).show()
            showBugDialog = false
            if (openWeb) {
                val title = Uri.encode("[$bugCategory] ${bugNote.take(80).ifBlank { "Android Bug Report" }}")
                val body = Uri.encode(
                    "**Device:** ${Build.MANUFACTURER} ${Build.MODEL} (Android ${Build.VERSION.RELEASE})\n" +
                        "**Version:** LogMMO v${BuildConfig.VERSION_NAME}\n" +
                        "**Category:** $bugCategory\n" +
                        "**Local Screenshot:** `qa_bugs/shots/$bugId.png`\n\n" +
                        "### What happened\n${bugNote.ifBlank { "(describe issue)" }}",
                )
                val issueUrl = "https://github.com/4cecoder/logmmo/issues/new?title=$title&body=$body"
                runCatching { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(issueUrl))) }
            }
        }

        LaunchedEffect(engineHandle) {
            if (engineHandle == 0L) return@LaunchedEffect
            var frames = 0
            var windowStart = System.nanoTime()
            while (true) {
                val t0 = System.nanoTime()
                val pauseBit = if (pulsePauseFrames > 0) {
                    pulsePauseFrames--
                    GbaBits.START
                } else {
                    0
                }
                val bits = hardwareBits.intValue or touchBits.intValue or pauseBit
                val dims = BuusNativeBridge.nativeStep(engineHandle, bits, frameBuffer)
                // Sync consolidated Pause -> Options settings live from Rust engine.
                val optMask = BuusNativeBridge.nativeRemasterOptions(engineHandle)
                if (optMask != 0) {
                    showTouchControls = (optMask and 1) != 0
                    floatingThumbstick = (optMask and 2) != 0
                    hapticsEnabled = (optMask and 4) != 0
                    showFps = (optMask and 8) != 0
                    val steps = ((optMask ushr 4) and 0xF).coerceIn(2, 10)
                    touchOpacity = steps / 10f
                }
                if (BuusNativeBridge.nativeTakeCoopAuthRequest(engineHandle)) {
                    Toast.makeText(
                        this@GameActivity,
                        "Discord sign-in required for Co-Op — opening LogMMO Auth...",
                        Toast.LENGTH_LONG,
                    ).show()
                    runCatching {
                        startActivity(
                            Intent(
                                Intent.ACTION_VIEW,
                                Uri.parse("https://4cecoder.github.io/logmmo/coop/"),
                            ),
                        )
                    }
                }
                if (BuusNativeBridge.nativeTakeUpdateRequest(engineHandle)) {
                    Toast.makeText(this@GameActivity, "Checking GitHub Releases...", Toast.LENGTH_SHORT).show()
                    Thread {
                        val result = runCatching {
                            val update = UpdateManager.checkForUpdate()
                            if (update == null) {
                                runOnUiThread {
                                    Toast.makeText(this@GameActivity, "LogMMO v${BuildConfig.VERSION_NAME} is up to date!", Toast.LENGTH_SHORT).show()
                                }
                                return@Thread
                            }
                            runOnUiThread {
                                Toast.makeText(this@GameActivity, "Downloading v${update.version}...", Toast.LENGTH_SHORT).show()
                            }
                            val apk = UpdateManager.downloadAndVerifyApk(this@GameActivity, update) {}
                            runOnUiThread {
                                Toast.makeText(this@GameActivity, "v${update.version} verified (SHA-256 OK)!", Toast.LENGTH_SHORT).show()
                                startActivity(UpdateManager.buildInstallIntent(this@GameActivity, apk))
                            }
                        }
                        result.onFailure { err ->
                            runOnUiThread {
                                Toast.makeText(this@GameActivity, "Update check failed: ${err.message}", Toast.LENGTH_SHORT).show()
                            }
                        }
                    }.start()
                }
                val w = ((dims ushr 16) and 0xFFFF).toInt().coerceAtLeast(1)
                val h = (dims and 0xFFFF).toInt().coerceAtLeast(1)
                if (bitmap.width != w || bitmap.height != h) {
                    bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
                }
                frameBuffer.rewind()
                bitmap.copyPixelsFromBuffer(frameBuffer)
                val mode = BuusNativeBridge.nativeScreenMode(engineHandle)
                if (mode != screenMode) {
                    screenMode = mode
                }
                val techId = BuusNativeBridge.nativeActiveTechnique(engineHandle)
                if (techId != activeTechniqueId) {
                    activeTechniqueId = techId
                }
                if (mode == 1 && touchBits.intValue != 0) {
                    touchBits.intValue = 0
                }
                frameTick++

                BuusNativeBridge.nativeTakeMusicWav(engineHandle)?.let { wav ->
                    audioEngine?.playMasteredMusicWav(wav)
                }
                val sfx = BuusNativeBridge.nativeDrainSfx(engineHandle)
                for (id in sfx) {
                    audioEngine?.playSfx(id)
                }

                frames++
                val now = System.nanoTime()
                if (now - windowStart >= 1_000_000_000L) {
                    fpsText = "$frames FPS"
                    frames = 0
                    windowStart = now
                }
                val elapsedMs = (now - t0) / 1_000_000L
                delay((16L - elapsedMs).coerceAtLeast(1L))
            }
        }

        Box(modifier = Modifier.fillMaxSize().background(Color.Black)) {
            // 16:9 nearest-neighbor game viewport with direct touch-screen tap support
            Canvas(
                modifier = Modifier
                    .fillMaxSize()
                    .pointerInput(engineHandle, hapticsEnabled) {
                        detectTapGestures { pos ->
                            if (engineHandle == 0L || viewport.dstW <= 0 || viewport.dstH <= 0) {
                                return@detectTapGestures
                            }
                            val gx = ((pos.x - viewport.offX) * viewport.imgW / viewport.dstW).roundToInt()
                            val gy = ((pos.y - viewport.offY) * viewport.imgH / viewport.dstH).roundToInt()
                            if (gx in 0 until viewport.imgW && gy in 0 until viewport.imgH) {
                                val handled = BuusNativeBridge.nativeTap(engineHandle, gx, gy)
                                if (handled && hapticsEnabled) {
                                    view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                                }
                            }
                        }
                    },
            ) {
                val _tick = frameTick // trigger redraw
                val img = bitmap.asImageBitmap()
                val scale = minOf(size.width / img.width, size.height / img.height)
                val dstW = (img.width * scale).roundToInt()
                val dstH = (img.height * scale).roundToInt()
                val offX = ((size.width - dstW) / 2f).roundToInt()
                val offY = ((size.height - dstH) / 2f).roundToInt()
                viewport.offX = offX
                viewport.offY = offY
                viewport.dstW = dstW
                viewport.dstH = dstH
                viewport.imgW = img.width
                viewport.imgH = img.height
                drawImage(
                    image = img,
                    dstOffset = IntOffset(offX, offY),
                    dstSize = IntSize(dstW, dstH),
                    filterQuality = FilterQuality.None,
                )
            }

            if (screenMode != 1) {
                if (showTouchControls) {
                    TouchControlsOverlay(
                        opacity = touchOpacity,
                        hapticsEnabled = hapticsEnabled,
                        floatingThumbstick = floatingThumbstick,
                        activeTechniqueId = activeTechniqueId,
                        onBitsChanged = { touchBits.intValue = it },
                        onOpenSettings = { pulsePauseFrames = 2 },
                    )
                } else {
                    SmallFloatingActionButton(
                        onClick = { pulsePauseFrames = 2 },
                        containerColor = Color(0x990A1024),
                        contentColor = SaiyanGold,
                        modifier = Modifier.align(Alignment.TopEnd).displayCutoutPadding().padding(12.dp),
                    ) {
                        Icon(Icons.Default.Settings, contentDescription = "Pause & Options")
                    }
                }
            }

            // Always-accessible 1-tap translucent Bug Report pill (flush top-left, cleanly out of the way)
            Surface(
                onClick = { openBugReporter() },
                color = Color(0x88101830),
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier
                    .align(Alignment.TopStart)
                    .padding(top = 6.dp, start = 4.dp),
            ) {
                Text(
                    text = "BUG",
                    color = SaiyanGold,
                    style = MaterialTheme.typography.labelSmall,
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                )
            }

            if (showBugDialog) {
                // Full-screen landscape-native Bug Reporter with custom compact QWERTY keyboard
                // (never triggers Android's giant native IME, keeping Save/Cancel always visible).
                val rows = listOf(
                    listOf("Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"),
                    listOf("A", "S", "D", "F", "G", "H", "J", "K", "L"),
                    listOf("Z", "X", "C", "V", "B", "N", "M", "DEL"),
                )
                val quickTags = listOf("ANIM", "STUCK", "UI", "FLIGHT", "AUDIO", "HITBOX")
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(Color(0xEB080E20))
                        .displayCutoutPadding()
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                ) {
                    Column(
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        // 1. Top Header Bar: Title + Category Chips + Always-Visible Action Buttons
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Text(
                                    text = "BUG REPORT",
                                    color = SaiyanGold,
                                    style = MaterialTheme.typography.titleSmall,
                                )
                                listOf("BUG", "VISUAL", "AUDIO", "UX").forEach { cat ->
                                    val selected = bugCategory == cat
                                    Surface(
                                        onClick = { bugCategory = cat },
                                        color = if (selected) SaiyanGold else Color(0xFF1A2544),
                                        shape = RoundedCornerShape(8.dp),
                                    ) {
                                        Text(
                                            text = cat,
                                            color = if (selected) Color(0xFF0A1024) else Color(0xFFD8E4FF),
                                            style = MaterialTheme.typography.labelSmall,
                                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                                        )
                                    }
                                }
                            }
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                OutlinedButton(
                                    onClick = { showBugDialog = false },
                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                                    modifier = Modifier.height(32.dp),
                                ) {
                                    Text("Cancel", style = MaterialTheme.typography.labelMedium)
                                }
                                OutlinedButton(
                                    onClick = { saveBugReport(openWeb = true) },
                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                                    modifier = Modifier.height(32.dp),
                                ) {
                                    Text("GitHub", style = MaterialTheme.typography.labelMedium)
                                }
                                Button(
                                    onClick = { saveBugReport(openWeb = false) },
                                    colors = ButtonDefaults.buttonColors(
                                        containerColor = Color(0xFF22C55E),
                                        contentColor = Color(0xFF04140A),
                                    ),
                                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 4.dp),
                                    modifier = Modifier.height(32.dp),
                                ) {
                                    Text("SAVE", style = MaterialTheme.typography.labelMedium)
                                }
                            }
                        }

                        // 2. Middle Row: Captured Screenshot Preview (left) + Live Note Box & Quick Tags (right)
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                            modifier = Modifier.fillMaxWidth().weight(0.38f),
                        ) {
                            bugSnapshot?.let { snap ->
                                Image(
                                    bitmap = snap.asImageBitmap(),
                                    contentDescription = "Captured frame",
                                    contentScale = ContentScale.Fit,
                                    modifier = Modifier
                                        .fillMaxHeight()
                                        .aspectRatio(16f / 9f)
                                        .clip(RoundedCornerShape(8.dp))
                                        .background(Color.Black),
                                )
                            }
                            Column(
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                                modifier = Modifier.weight(1f).fillMaxHeight(),
                            ) {
                                Surface(
                                    color = Color(0xFF101933),
                                    shape = RoundedCornerShape(8.dp),
                                    modifier = Modifier.fillMaxWidth().weight(1f),
                                ) {
                                    Text(
                                        text = if (bugNote.isEmpty()) "Tap keys below to describe bug..." else "${bugNote}_",
                                        color = if (bugNote.isEmpty()) Color(0xFF7A8DB3) else Color(0xFFF4F8FF),
                                        style = MaterialTheme.typography.bodyMedium,
                                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                                    )
                                }
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    quickTags.forEach { tag ->
                                        Surface(
                                            onClick = {
                                                if (hapticsEnabled) {
                                                    view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                                                }
                                                bugNote = if (bugNote.isEmpty()) tag.lowercase() else "$bugNote ${tag.lowercase()}"
                                            },
                                            color = Color(0xFF1E2D52),
                                            shape = RoundedCornerShape(6.dp),
                                        ) {
                                            Text(
                                                text = "+$tag",
                                                color = Color(0xFFA8C8FF),
                                                style = MaterialTheme.typography.labelSmall,
                                                modifier = Modifier.padding(horizontal = 7.dp, vertical = 3.dp),
                                            )
                                        }
                                    }
                                }
                            }
                        }

                        // 3. Compact Custom Landscape QWERTY Keyboard (zero native IME!)
                        Column(
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                            modifier = Modifier.fillMaxWidth().weight(0.50f),
                        ) {
                            rows.forEach { rowKeys ->
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                    modifier = Modifier.fillMaxWidth().weight(1f),
                                ) {
                                    rowKeys.forEach { key ->
                                        val isDel = key == "DEL"
                                        Surface(
                                            onClick = {
                                                if (hapticsEnabled) {
                                                    view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                                                }
                                                bugNote = if (isDel) {
                                                    bugNote.dropLast(1)
                                                } else {
                                                    bugNote + key.lowercase()
                                                }
                                            },
                                            color = if (isDel) Color(0xFF4A1D2A) else Color(0xFF1A2646),
                                            shape = RoundedCornerShape(6.dp),
                                            modifier = Modifier
                                                .weight(if (isDel) 1.5f else 1f)
                                                .fillMaxHeight(),
                                        ) {
                                            Box(contentAlignment = Alignment.Center) {
                                                Text(
                                                    text = if (isDel) "⌫" else key,
                                                    color = if (isDel) Color(0xFFFFB4C0) else Color(0xFFF0F5FF),
                                                    style = MaterialTheme.typography.labelLarge,
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                            // Bottom spacebar + clear + instant save row (all with tactile haptics)
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                modifier = Modifier.fillMaxWidth().weight(0.95f),
                            ) {
                                Surface(
                                    onClick = {
                                        if (hapticsEnabled) {
                                            view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                                        }
                                        bugNote = ""
                                    },
                                    color = Color(0xFF282238),
                                    shape = RoundedCornerShape(6.dp),
                                    modifier = Modifier.weight(1.2f).fillMaxHeight(),
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Text("CLEAR", color = Color(0xFFCBD5E1), style = MaterialTheme.typography.labelMedium)
                                    }
                                }
                                Surface(
                                    onClick = {
                                        if (hapticsEnabled) {
                                            view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                                        }
                                        bugNote += " "
                                    },
                                    color = Color(0xFF1D2C52),
                                    shape = RoundedCornerShape(6.dp),
                                    modifier = Modifier.weight(4.5f).fillMaxHeight(),
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Text("SPACE", color = Color(0xFFE2ECFF), style = MaterialTheme.typography.labelMedium)
                                    }
                                }
                                Surface(
                                    onClick = {
                                        if (hapticsEnabled) {
                                            view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                                        }
                                        saveBugReport(openWeb = false)
                                    },
                                    color = Color(0xFF22C55E),
                                    shape = RoundedCornerShape(6.dp),
                                    modifier = Modifier.weight(1.6f).fillMaxHeight(),
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Text("SAVE", color = Color(0xFF04140A), style = MaterialTheme.typography.labelLarge)
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if (showFps) {
                Surface(
                    color = Color(0x880A0F22),
                    shape = MaterialTheme.shapes.small,
                    modifier = Modifier.align(Alignment.TopCenter).padding(top = 8.dp),
                ) {
                    Text(
                        text = fpsText,
                        color = SaiyanGold,
                        style = MaterialTheme.typography.labelSmall,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
            }
        }
    }

    private fun mapKeyCode(keyCode: Int): Int = when (keyCode) {
        KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_W -> GbaBits.UP
        KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_S -> GbaBits.DOWN
        KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_A -> GbaBits.LEFT
        KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_D -> GbaBits.RIGHT
        KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_Z, KeyEvent.KEYCODE_SPACE -> GbaBits.A
        KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_X -> GbaBits.B
        KeyEvent.KEYCODE_BUTTON_L1, KeyEvent.KEYCODE_Q -> GbaBits.L
        KeyEvent.KEYCODE_BUTTON_R1, KeyEvent.KEYCODE_E -> GbaBits.R
        KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_ENTER -> GbaBits.START
        KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_DEL -> GbaBits.SELECT
        else -> 0
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent?): Boolean {
        val bit = mapKeyCode(keyCode)
        if (bit != 0) {
            hardwareBits.intValue = hardwareBits.intValue or bit
            return true
        }
        return super.onKeyDown(keyCode, event)
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent?): Boolean {
        val bit = mapKeyCode(keyCode)
        if (bit != 0) {
            hardwareBits.intValue = hardwareBits.intValue and bit.inv()
            return true
        }
        return super.onKeyUp(keyCode, event)
    }

    override fun onGenericMotionEvent(event: MotionEvent?): Boolean {
        if (event != null) {
            val hx = event.getAxisValue(MotionEvent.AXIS_HAT_X)
            val hy = event.getAxisValue(MotionEvent.AXIS_HAT_Y)
            val lx = event.getAxisValue(MotionEvent.AXIS_X)
            val ly = event.getAxisValue(MotionEvent.AXIS_Y)
            val x = if (kotlin.math.abs(hx) > 0.3f) hx else lx
            val y = if (kotlin.math.abs(hy) > 0.3f) hy else ly
            var dir = 0
            if (x < -0.35f) dir = dir or GbaBits.LEFT
            if (x > 0.35f) dir = dir or GbaBits.RIGHT
            if (y < -0.35f) dir = dir or GbaBits.UP
            if (y > 0.35f) dir = dir or GbaBits.DOWN
            val mask = GbaBits.UP or GbaBits.DOWN or GbaBits.LEFT or GbaBits.RIGHT
            hardwareBits.intValue = (hardwareBits.intValue and mask.inv()) or dir
            return true
        }
        return super.onGenericMotionEvent(event)
    }

    override fun onPause() {
        super.onPause()
        audioEngine?.pause()
    }

    override fun onResume() {
        super.onResume()
        hideSystemBars()
        audioEngine?.resume()
    }

    override fun onDestroy() {
        audioEngine?.release()
        audioEngine = null
        if (engineHandle != 0L) {
            BuusNativeBridge.nativeDestroy(engineHandle)
            engineHandle = 0L
        }
        super.onDestroy()
    }
}
