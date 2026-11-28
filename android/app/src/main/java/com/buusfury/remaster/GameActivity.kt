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
        engineHandle = BuusNativeBridge.nativeInit(assetsDir.absolutePath, savePath.absolutePath)
        audioEngine = AudioEngine(this, assetsDir)

        setContent {
            BuusFuryTheme {
                GamePlayScreen()
            }
        }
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
        var showSettings by remember { mutableStateOf(false) }
        var showTouchControls by remember { mutableStateOf(true) }
        var floatingThumbstick by remember { mutableStateOf(true) }
        var touchOpacity by remember { mutableFloatStateOf(0.82f) }
        var hapticsEnabled by remember { mutableStateOf(true) }
        var showFps by remember { mutableStateOf(false) }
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
            Toast.makeText(this@GameActivity, "Saved $bugId to qa_bugs!", Toast.LENGTH_SHORT).show()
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
                val bits = hardwareBits.intValue or touchBits.intValue
                val dims = BuusNativeBridge.nativeStep(engineHandle, bits, frameBuffer)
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
                        onOpenSettings = { showSettings = true },
                    )
                } else {
                    SmallFloatingActionButton(
                        onClick = { showSettings = true },
                        containerColor = Color(0x990A1024),
                        contentColor = SaiyanGold,
                        modifier = Modifier.align(Alignment.TopEnd).displayCutoutPadding().padding(12.dp),
                    ) {
                        Icon(Icons.Default.Settings, contentDescription = "Settings")
                    }
                }
            }

            // Always-accessible 1-tap translucent Bug Report pill (top-center-right, out of thumb zones)
            Surface(
                onClick = { openBugReporter() },
                color = Color(0x99121B36),
                shape = RoundedCornerShape(14.dp),
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .displayCutoutPadding()
                    .padding(top = 10.dp, end = 64.dp),
            ) {
                Text(
                    text = "BUG",
                    color = SaiyanGold,
                    style = MaterialTheme.typography.labelSmall,
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                )
            }

            if (showBugDialog) {
                AlertDialog(
                    onDismissRequest = { showBugDialog = false },
                    title = { Text("Report Bug (Android)") },
                    text = {
                        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            bugSnapshot?.let { snap ->
                                Image(
                                    bitmap = snap.asImageBitmap(),
                                    contentDescription = "Captured frame",
                                    contentScale = ContentScale.Fit,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(110.dp)
                                        .clip(RoundedCornerShape(8.dp))
                                        .background(Color.Black),
                                )
                            }
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                listOf("BUG", "VISUAL", "AUDIO", "UX").forEach { cat ->
                                    FilterChip(
                                        selected = bugCategory == cat,
                                        onClick = { bugCategory = cat },
                                        label = { Text(cat) },
                                    )
                                }
                            }
                            OutlinedTextField(
                                value = bugNote,
                                onValueChange = { bugNote = it },
                                label = { Text("What happened?") },
                                placeholder = { Text("e.g. Gohan didn't land on pad") },
                                minLines = 2,
                                maxLines = 4,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    },
                    confirmButton = {
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            TextButton(onClick = { saveBugReport(openWeb = true) }) {
                                Text("GitHub")
                            }
                            Button(onClick = { saveBugReport(openWeb = false) }) {
                                Text("Save")
                            }
                        }
                    },
                    dismissButton = {
                        TextButton(onClick = { showBugDialog = false }) {
                            Text("Cancel")
                        }
                    },
                )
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

            if (showSettings) {
                ModalBottomSheet(onDismissRequest = { showSettings = false }) {
                    Column(
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                        modifier = Modifier.fillMaxWidth().padding(24.dp),
                    ) {
                        Text("Buu's Fury HD — Quick Settings", style = MaterialTheme.typography.titleMedium)
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text("Show Touch Controls")
                            Switch(checked = showTouchControls, onCheckedChange = { showTouchControls = it })
                        }
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text("Floating Analog Thumbstick")
                            Switch(checked = floatingThumbstick, onCheckedChange = { floatingThumbstick = it })
                        }
                        Text("Touch Controls Opacity (${(touchOpacity * 100).roundToInt()}%)")
                        Slider(value = touchOpacity, onValueChange = { touchOpacity = it }, valueRange = 0.2f..1.0f)
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text("Haptic Feedback")
                            Switch(checked = hapticsEnabled, onCheckedChange = { hapticsEnabled = it })
                        }
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text("Show FPS Counter")
                            Switch(checked = showFps, onCheckedChange = { showFps = it })
                        }
                        Spacer(Modifier.height(12.dp))
                    }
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
