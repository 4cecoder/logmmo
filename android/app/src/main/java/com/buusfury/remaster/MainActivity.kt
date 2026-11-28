package com.buusfury.remaster

import android.content.Intent
import android.graphics.BitmapFactory
import android.os.Bundle
import android.view.HapticFeedbackConstants
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.animation.core.*
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.buusfury.remaster.ui.AccentAmber
import com.buusfury.remaster.ui.BuusFuryTheme
import com.buusfury.remaster.ui.DeepTwilight
import com.buusfury.remaster.ui.KiCyan
import com.buusfury.remaster.ui.SaiyanGold
import kotlin.math.PI
import kotlin.math.roundToInt
import kotlin.math.sin

class MainActivity : ComponentActivity() {
    companion object {
        init {
            System.loadLibrary("buus_android")
        }

        @JvmStatic
        external fun nativePackGbaRomToObb(romBytes: ByteArray, outObbPath: String): String

        @JvmStatic
        external fun nativeCarveProgress(): Float

        @JvmStatic
        external fun nativeCarveStatus(): String
    }

    private val viewModel: LauncherViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        CrashReporter.installAndFlush(this)
        handleIncomingDeepLink(intent)
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
        )
        setContent {
            BuusFuryTheme {
                val state by viewModel.uiState.collectAsStateWithLifecycle()
                val pickCartridge = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
                    if (uri != null) {
                        val shouldAutoLaunch = !state.assetsReady
                        viewModel.importCartridgeUri(
                            uri = uri,
                            autoLaunchOnReady = shouldAutoLaunch,
                            onReadyToPlay = {
                                runOnUiThread {
                                    startActivity(Intent(this, GameActivity::class.java))
                                }
                            },
                        )
                    }
                }
                val pickSave = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
                    if (uri != null) viewModel.importSaveUri(uri)
                }

                GamifiedLauncherScreen(
                    state = state,
                    onPickCartridge = { pickCartridge.launch(arrayOf("*/*")) },
                    onImportSave = { pickSave.launch(arrayOf("*/*")) },
                    onRefresh = { viewModel.refresh() },
                    onUpdate = {
                        viewModel.installOrDownloadUpdate { apkFile ->
                            runOnUiThread {
                                startActivity(UpdateManager.buildInstallIntent(this, apkFile))
                            }
                        }
                    },
                    onPlay = {
                        startActivity(Intent(this, GameActivity::class.java))
                    },
                )
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingDeepLink(intent)
    }

    /** Silently consumes `logmmo://auth/callback?...` and `logmmo://coop/join?code=...` handoffs. */
    private fun handleIncomingDeepLink(intent: Intent?) {
        val uri = intent?.data ?: return
        if (uri.scheme != "logmmo") return
        val host = uri.host.orEmpty()
        val handoffFile = java.io.File(filesDir, "handoff.json")
        runCatching {
            val obj = if (handoffFile.isFile) {
                org.json.JSONObject(handoffFile.readText())
            } else {
                org.json.JSONObject()
            }
            when (host) {
                "auth" -> {
                    uri.getQueryParameter("code")?.let { obj.put("discord_code", it) }
                    uri.getQueryParameter("state")?.let { obj.put("discord_state", it) }
                    obj.put("auth_received_at", System.currentTimeMillis())
                    handoffFile.writeText(obj.toString())
                    android.widget.Toast.makeText(
                        this,
                        "Discord login handed off to LogMMO!",
                        android.widget.Toast.LENGTH_SHORT,
                    ).show()
                }
                "coop" -> {
                    val roomCode = uri.getQueryParameter("code")?.trim()?.uppercase().orEmpty()
                    if (roomCode.isNotEmpty()) {
                        obj.put("coop_room_code", roomCode)
                        obj.put("coop_received_at", System.currentTimeMillis())
                        handoffFile.writeText(obj.toString())
                        android.widget.Toast.makeText(
                            this,
                            "Joining Co-Op Room $roomCode...",
                            android.widget.Toast.LENGTH_SHORT,
                        ).show()
                        if (viewModel.uiState.value.assetsReady) {
                            startActivity(Intent(this, GameActivity::class.java))
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun GamifiedLauncherScreen(
    state: LauncherUiState,
    onPickCartridge: () -> Unit,
    onImportSave: () -> Unit,
    onRefresh: () -> Unit,
    onUpdate: () -> Unit,
    onPlay: () -> Unit,
) {
    val view = LocalView.current
    var showDataSheet by remember { mutableStateOf(false) }

    val heroBitmap = remember(state.heroArtPath) {
        state.heroArtPath?.let { path ->
            runCatching { BitmapFactory.decodeFile(path)?.asImageBitmap() }.getOrNull()
        }
    }

    val infinite = rememberInfiniteTransition(label = "launcherAnim")
    val kenBurnsScale by infinite.animateFloat(
        initialValue = 1.0f,
        targetValue = 1.07f,
        animationSpec = infiniteRepeatable(
            animation = tween(14000, easing = FastOutSlowInEasing),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "kenBurns",
    )
    val particlePhase by infinite.animateFloat(
        initialValue = 0f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(
            animation = tween(7500, easing = LinearEasing),
            repeatMode = RepeatMode.Restart,
        ),
        label = "particles",
    )
    val ctaGlow by infinite.animateFloat(
        initialValue = 0.55f,
        targetValue = 1.0f,
        animationSpec = infiniteRepeatable(
            animation = tween(1600, easing = FastOutSlowInEasing),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "ctaGlow",
    )
    val shimmerPos by infinite.animateFloat(
        initialValue = -0.4f,
        targetValue = 1.4f,
        animationSpec = infiniteRepeatable(
            animation = tween(2600, easing = LinearEasing),
            repeatMode = RepeatMode.Restart,
        ),
        label = "shimmer",
    )

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(DeepTwilight),
    ) {
        // 1. Full-bleed animated HD Dragon Ball Z hero backdrop
        if (heroBitmap != null) {
            Image(
                bitmap = heroBitmap,
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier
                    .fillMaxSize()
                    .scale(kenBurnsScale),
            )
        } else {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(
                        Brush.radialGradient(
                            colors = listOf(Color(0xFF1F3478), DeepTwilight, Color(0xFF040712)),
                            radius = 1200f,
                        ),
                    ),
            )
        }

        // 2. Cinematic twilight vignette scrim for razor-sharp title & CTA readability
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(
                    Brush.verticalGradient(
                        0.0f to Color(0xCC060A18),
                        0.32f to Color(0x55080E24),
                        0.68f to Color(0xAA070B1C),
                        1.0f to Color(0xF2050814),
                    ),
                ),
        )

        // 3. Live 60 FPS rising Ki Aura embers
        KiAuraParticles(
            phase = particlePhase,
            modifier = Modifier.fillMaxSize(),
        )

        // 4a. Top-left 1-tap Auto-Update pill when a newer GitHub Release is available / pre-staged
        state.availableUpdate?.let { update ->
            val isStagedReady = !state.readyUpdateApkPath.isNullOrEmpty()
            val pillAccent = if (isStagedReady) Color(0xFF56F090) else SaiyanGold
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                modifier = Modifier
                    .align(Alignment.TopStart)
                    .statusBarsPadding()
                    .displayCutoutPadding()
                    .padding(top = 12.dp, start = 16.dp)
                    .clip(RoundedCornerShape(50))
                    .background(Color(0xDD1E293B))
                    .border(1.dp, pillAccent, RoundedCornerShape(50))
                    .clickable {
                        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                        onUpdate()
                    }
                    .padding(horizontal = 12.dp, vertical = 8.dp),
            ) {
                Icon(
                    imageVector = if (isStagedReady) Icons.Rounded.InstallMobile else Icons.Rounded.SystemUpdate,
                    contentDescription = if (isStagedReady) "Install staged update" else "Update available",
                    tint = pillAccent,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = when {
                        isStagedReady -> "Install v${update.version}"
                        state.downloadingUpdate -> "Staging ${(state.updateProgress * 100).roundToInt()}%"
                        else -> "Update v${update.version}"
                    },
                    color = pillAccent,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.ExtraBold,
                )
            }
        }

        // 4. Subtle top-right Data & Saves gear icon (hides all OBB/save management until needed)
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .align(Alignment.TopEnd)
                .statusBarsPadding()
                .displayCutoutPadding()
                .padding(top = 12.dp, end = 16.dp)
                .size(42.dp)
                .clip(CircleShape)
                .background(Color(0x880B1228))
                .border(1.dp, Color(0x44FFFFFF), CircleShape)
                .clickable {
                    view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                    showDataSheet = true
                },
        ) {
            Icon(
                imageVector = Icons.Rounded.Tune,
                contentDescription = "Data & Saves",
                tint = SaiyanGold,
                modifier = Modifier.size(22.dp),
            )
        }

        // 5. Pure Game Title Lockup + Super Saiyan Primary CTA
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.SpaceBetween,
            modifier = Modifier
                .fillMaxSize()
                .statusBarsPadding()
                .navigationBarsPadding()
                .padding(horizontal = 28.dp, vertical = 32.dp),
        ) {
            // Top Hero Title Lockup
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                modifier = Modifier.padding(top = 42.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier
                        .clip(RoundedCornerShape(50))
                        .background(Color(0x99121B3A))
                        .border(1.dp, SaiyanGold.copy(alpha = 0.7f), RoundedCornerShape(50))
                        .padding(horizontal = 14.dp, vertical = 5.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Star,
                        contentDescription = null,
                        tint = SaiyanGold,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = "DRAGON BALL Z",
                        color = SaiyanGold,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.ExtraBold,
                        letterSpacing = 2.4.sp,
                    )
                    Icon(
                        imageVector = Icons.Rounded.Star,
                        contentDescription = null,
                        tint = SaiyanGold,
                        modifier = Modifier.size(14.dp),
                    )
                }

                Spacer(Modifier.height(14.dp))

                Text(
                    text = "BUU'S FURY",
                    textAlign = TextAlign.Center,
                    style = TextStyle(
                        color = Color.White,
                        fontSize = 44.sp,
                        fontWeight = FontWeight.Black,
                        letterSpacing = 2.sp,
                        shadow = Shadow(
                            color = Color(0xCC000000),
                            offset = Offset(0f, 6f),
                            blurRadius = 18f,
                        ),
                    ),
                )

                Spacer(Modifier.height(4.dp))

                Text(
                    text = "HD REMASTER",
                    color = KiCyan,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Bold,
                    letterSpacing = 4.sp,
                )
            }

            // Bottom Action Zone (Pure PLAY / CONTINUE when ready; clean setup only when needed)
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(14.dp),
                modifier = Modifier
                    .widthIn(max = 420.dp)
                    .fillMaxWidth()
                    .padding(bottom = 16.dp),
            ) {
                state.errorText?.let { err ->
                    Text(
                        text = err,
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                        textAlign = TextAlign.Center,
                    )
                }

                when {
                    state.extracting -> {
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(20.dp))
                                .background(Color(0xBB0B1228))
                                .border(1.dp, SaiyanGold.copy(alpha = 0.5f), RoundedCornerShape(20.dp))
                                .padding(20.dp),
                        ) {
                            Text(
                                text = "POWERING UP... ${(state.progress * 100).roundToInt()}%",
                                color = SaiyanGold,
                                fontWeight = FontWeight.ExtraBold,
                                letterSpacing = 1.6.sp,
                                fontSize = 13.sp,
                            )
                            LinearProgressIndicator(
                                progress = { state.progress },
                                color = SaiyanGold,
                                trackColor = Color(0xFF1F2D5C),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(8.dp)
                                    .clip(RoundedCornerShape(4.dp)),
                            )
                        }
                    }

                    state.assetsReady -> {
                        SuperSaiyanPlayButton(
                            label = if (state.saveExists) "CONTINUE" else "PLAY",
                            glowAlpha = ctaGlow,
                            shimmerPos = shimmerPos,
                            onClick = {
                                view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                                onPlay()
                            },
                        )
                    }

                    else -> {
                        SuperSaiyanPlayButton(
                            label = "PICK GBA CARTRIDGE",
                            glowAlpha = ctaGlow,
                            shimmerPos = shimmerPos,
                            onClick = {
                                view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                                onPickCartridge()
                            },
                        )
                    }
                }
            }
        }

        // 5b. 6-year-old-proof full-screen Cartridge Setup Overlay when no verified OBB / assets exist yet
        if (!state.checkingAssets && !state.assetsReady) {
            CartridgeSetupOverlay(
                state = state,
                glowAlpha = ctaGlow,
                shimmerPos = shimmerPos,
                onPickCartridge = {
                    view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                    onPickCartridge()
                },
                onPickObb = {
                    view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                    onPickCartridge()
                },
            )
        }

        // 6. Hidden-until-needed Data & Save Management Sheet
        if (showDataSheet) {
            ModalBottomSheet(
                onDismissRequest = { showDataSheet = false },
                containerColor = Color(0xFF0E1630),
            ) {
                Column(
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .navigationBarsPadding()
                        .padding(horizontal = 24.dp, vertical = 12.dp),
                ) {
                    Text(
                        text = "Game Data & Saves",
                        style = MaterialTheme.typography.titleMedium,
                        color = SaiyanGold,
                        fontWeight = FontWeight.Bold,
                    )

                    Row(
                        horizontalArrangement = Arrangement.SpaceBetween,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Data Pack (.obb)", color = Color(0xFFB8C8E8))
                        Text(
                            text = if (state.assetsReady) "Loaded (${state.obbSizeMb} MB)" else "Not Installed",
                            color = if (state.assetsReady) Color(0xFF56F090) else AccentAmber,
                            fontWeight = FontWeight.SemiBold,
                        )
                    }

                    Row(
                        horizontalArrangement = Arrangement.SpaceBetween,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Save File (save.eep)", color = Color(0xFFB8C8E8))
                        Text(
                            text = if (state.saveExists) state.saveUpdatedLabel else "Fresh Save",
                            color = KiCyan,
                            fontWeight = FontWeight.SemiBold,
                        )
                    }

                    HorizontalDivider(color = Color(0x33FFFFFF))

                    Row(
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        OutlinedButton(
                            onClick = {
                                showDataSheet = false
                                onPickCartridge()
                            },
                            modifier = Modifier.weight(1f),
                        ) {
                            Icon(Icons.Rounded.FolderOpen, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("Import .gba / .obb")
                        }
                        OutlinedButton(
                            onClick = {
                                showDataSheet = false
                                onImportSave()
                            },
                            modifier = Modifier.weight(1f),
                        ) {
                            Icon(Icons.Rounded.Save, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("Import Save")
                        }
                    }

                    TextButton(
                        onClick = {
                            showDataSheet = false
                            onRefresh()
                        },
                        modifier = Modifier.align(Alignment.End),
                    ) {
                        Icon(Icons.Rounded.Refresh, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("Re-verify Assets")
                    }

                    Spacer(Modifier.height(8.dp))
                }
            }
        }
    }
}

@Composable
private fun CartridgeSetupOverlay(
    state: LauncherUiState,
    glowAlpha: Float,
    shimmerPos: Float,
    onPickCartridge: () -> Unit,
    onPickObb: () -> Unit,
) {
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .fillMaxSize()
            .background(Color(0xD9050814))
            .statusBarsPadding()
            .navigationBarsPadding()
            .padding(horizontal = 24.dp, vertical = 28.dp),
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(18.dp),
            modifier = Modifier
                .widthIn(max = 440.dp)
                .fillMaxWidth()
                .clip(RoundedCornerShape(28.dp))
                .background(
                    Brush.verticalGradient(
                        colors = listOf(Color(0xF5111B3B), Color(0xF50A1026)),
                    ),
                )
                .border(
                    width = 1.5.dp,
                    color = SaiyanGold.copy(alpha = 0.55f),
                    shape = RoundedCornerShape(28.dp),
                )
                .padding(horizontal = 24.dp, vertical = 28.dp),
        ) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .size(72.dp)
                    .clip(CircleShape)
                    .background(
                        Brush.radialGradient(
                            colors = listOf(
                                SaiyanGold.copy(alpha = 0.35f),
                                Color(0xFF1A2652),
                            ),
                        ),
                    )
                    .border(1.5.dp, SaiyanGold.copy(alpha = 0.75f), CircleShape),
            ) {
                Icon(
                    imageVector = Icons.Rounded.SportsEsports,
                    contentDescription = null,
                    tint = SaiyanGold,
                    modifier = Modifier.size(36.dp),
                )
            }

            Text(
                text = "Insert Your Buu's Fury Cartridge",
                color = Color.White,
                fontSize = 24.sp,
                fontWeight = FontWeight.Black,
                textAlign = TextAlign.Center,
                lineHeight = 30.sp,
            )

            Text(
                text = "Tap below to pick your .gba file from Downloads. LogMMO will set up everything automatically on your phone.",
                color = Color(0xFFC8D6F0),
                fontSize = 15.sp,
                textAlign = TextAlign.Center,
                lineHeight = 22.sp,
            )

            state.errorText?.let { err ->
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(14.dp))
                        .background(Color(0x33FF5252))
                        .border(1.dp, Color(0x88FF6B6B), RoundedCornerShape(14.dp))
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.ErrorOutline,
                        contentDescription = null,
                        tint = Color(0xFFFF8A80),
                        modifier = Modifier.size(20.dp),
                    )
                    Text(
                        text = err,
                        color = Color(0xFFFFCDD2),
                        fontSize = 13.sp,
                        lineHeight = 18.sp,
                    )
                }
            }

            if (state.extracting) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(18.dp))
                        .background(Color(0xAA080E22))
                        .border(1.dp, SaiyanGold.copy(alpha = 0.45f), RoundedCornerShape(18.dp))
                        .padding(horizontal = 18.dp, vertical = 18.dp),
                ) {
                    CircularProgressIndicator(
                        color = SaiyanGold,
                        trackColor = Color(0xFF1F2D5C),
                        strokeWidth = 3.5.dp,
                        modifier = Modifier.size(32.dp),
                    )
                    Text(
                        text = state.statusText.ifBlank { "Verifying & packing cartridge..." },
                        color = SaiyanGold,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Bold,
                        textAlign = TextAlign.Center,
                    )
                    LinearProgressIndicator(
                        progress = { state.progress.coerceIn(0.05f, 1f) },
                        color = SaiyanGold,
                        trackColor = Color(0xFF1F2D5C),
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(8.dp)
                            .clip(RoundedCornerShape(4.dp)),
                    )
                }
            } else {
                Spacer(Modifier.height(4.dp))

                SuperSaiyanPlayButton(
                    label = "Pick GBA Cartridge (.gba)",
                    glowAlpha = glowAlpha,
                    shimmerPos = shimmerPos,
                    onClick = onPickCartridge,
                    icon = Icons.Rounded.FolderOpen,
                    letterSpacing = 0.8.sp,
                    fontSize = 16.sp,
                )

                TextButton(onClick = onPickObb) {
                    Text(
                        text = "Already have an .obb file?",
                        color = KiCyan,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
            }
        }
    }
}

@Composable
private fun SuperSaiyanPlayButton(
    label: String,
    glowAlpha: Float,
    shimmerPos: Float,
    onClick: () -> Unit,
    icon: androidx.compose.ui.graphics.vector.ImageVector = Icons.Rounded.PlayArrow,
    letterSpacing: androidx.compose.ui.unit.TextUnit = 2.4.sp,
    fontSize: androidx.compose.ui.unit.TextUnit = 18.sp,
) {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val scale by animateFloatAsState(
        targetValue = if (pressed) 0.96f else 1f,
        animationSpec = spring(stiffness = Spring.StiffnessHigh, dampingRatio = Spring.DampingRatioMediumBouncy),
        label = "playScale",
    )

    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .fillMaxWidth()
            .height(62.dp)
            .scale(scale)
            .clip(RoundedCornerShape(31.dp))
            .background(
                Brush.horizontalGradient(
                    colors = listOf(Color(0xFFE09218), SaiyanGold, Color(0xFFFFE47A), SaiyanGold, Color(0xFFD98612)),
                ),
            )
            .border(
                width = 2.dp,
                color = Color(0xFFFFF3B0).copy(alpha = glowAlpha),
                shape = RoundedCornerShape(31.dp),
            )
            .clickable(
                interactionSource = interaction,
                indication = null,
                onClick = onClick,
            ),
    ) {
        // Sweeping specular energy shimmer
        Canvas(modifier = Modifier.fillMaxSize()) {
            val sx = size.width * shimmerPos
            drawRect(
                brush = Brush.linearGradient(
                    colors = listOf(
                        Color.Transparent,
                        Color.White.copy(alpha = 0.32f),
                        Color.Transparent,
                    ),
                    start = Offset(sx - 80f, 0f),
                    end = Offset(sx + 80f, size.height),
                ),
            )
        }

        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = Color(0xFF1E1300),
                modifier = Modifier.size(26.dp),
            )
            Spacer(Modifier.width(8.dp))
            Text(
                text = label,
                color = Color(0xFF1E1300),
                fontSize = fontSize,
                fontWeight = FontWeight.Black,
                letterSpacing = letterSpacing,
            )
        }
    }
}

@Composable
private fun KiAuraParticles(
    phase: Float,
    modifier: Modifier = Modifier,
) {
    Canvas(modifier = modifier) {
        val count = 24
        for (i in 0 until count) {
            val seed = i * 0.6180339f
            val baseX = ((seed * 3.7f) % 1f) * size.width
            val progress = (phase + (seed * 1.9f) % 1f) % 1f
            val y = size.height * (1.05f - progress * 1.15f)
            val drift = sin((progress * 2f * PI + i).toDouble()).toFloat() * 22f
            val x = baseX + drift
            val alpha = sin(progress * PI).toFloat().coerceIn(0f, 1f) * 0.65f
            val radius = (2.5f + (i % 4) * 1.6f)
            val color = if (i % 3 == 0) KiCyan else SaiyanGold

            drawCircle(
                color = color.copy(alpha = alpha * 0.35f),
                radius = radius * 2.8f,
                center = Offset(x, y),
            )
            drawCircle(
                color = Color.White.copy(alpha = alpha * 0.85f),
                radius = radius * 0.7f,
                center = Offset(x, y),
            )
        }
    }
}
