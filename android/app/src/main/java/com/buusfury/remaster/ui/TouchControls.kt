package com.buusfury.remaster.ui

import android.view.HapticFeedbackConstants
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.buusfury.remaster.GbaBits
import kotlin.math.PI
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.sin

/**
 * Native Android Action-RPG touch interface designed for Pixel 9 Pro XL:
 * - Floating dynamic analog thumbstick across the left playfield half
 * - Ergonomic bottom-right skill orb arc (Melee, Ki Blast, Technique Cycle, Power/Utility)
 * - Cutout-safe glassmorphic top-right utility dock (Map, Pause, Settings)
 */
@Composable
fun TouchControlsOverlay(
    opacity: Float,
    hapticsEnabled: Boolean,
    floatingThumbstick: Boolean,
    activeTechniqueId: Int = 0,
    onBitsChanged: (Int) -> Unit,
    onOpenSettings: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var stickBits by remember { mutableIntStateOf(0) }
    var actionBits by remember { mutableIntStateOf(0) }

    LaunchedEffect(stickBits, actionBits) {
        onBitsChanged(stickBits or actionBits)
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .displayCutoutPadding()
            .alpha(opacity),
    ) {
        // Left half: Dynamic Floating Analog Thumbstick
        DynamicAnalogThumbstick(
            floating = floatingThumbstick,
            hapticsEnabled = hapticsEnabled,
            onDirectionChanged = { stickBits = it },
            modifier = Modifier
                .align(Alignment.BottomStart)
                .fillMaxWidth(0.46f)
                .fillMaxHeight(0.82f),
        )

        // Top-right: Sleek glassmorphic utility dock (Map / Pause / Settings)
        UtilityDock(
            hapticsEnabled = hapticsEnabled,
            onToggleBit = { mask, down ->
                actionBits = if (down) actionBits or mask else actionBits and mask.inv()
            },
            onOpenSettings = onOpenSettings,
            modifier = Modifier
                .align(Alignment.TopEnd)
                .padding(top = 12.dp, end = 16.dp),
        )

        // Bottom-right: Ergonomic Action-RPG Skill Orb Arc
        Box(
            modifier = Modifier
                .align(Alignment.BottomEnd)
                .padding(end = 22.dp, bottom = 20.dp)
                .size(196.dp),
        ) {
            val techStyle = remember(activeTechniqueId) { techniqueOrbStyle(activeTechniqueId) }

            // Outer-left micro-orb: Power / Transform / Switch (R)
            SkillOrbButton(
                icon = Icons.Rounded.Flare,
                contentDescription = "Power",
                accent = SaiyanGold,
                size = 44.dp,
                iconSize = 20.dp,
                bit = GbaBits.R,
                hapticsEnabled = hapticsEnabled,
                onToggle = { mask, down ->
                    actionBits = if (down) actionBits or mask else actionBits and mask.inv()
                },
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .offset(x = (-104).dp, y = (-84).dp),
            )

            // Outer-top micro-orb: Cycle Ki Technique (L)
            SkillOrbButton(
                icon = Icons.Rounded.Sync,
                contentDescription = "Cycle Technique",
                accent = techStyle.accent,
                size = 46.dp,
                iconSize = 22.dp,
                bit = GbaBits.L,
                hapticsEnabled = hapticsEnabled,
                onToggle = { mask, down ->
                    actionBits = if (down) actionBits or mask else actionBits and mask.inv()
                },
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .offset(x = (-22).dp, y = (-104).dp),
            )

            // Secondary orb: Active Ki Technique (B) with dynamic custom icon + label
            TechniqueSkillOrbButton(
                techId = activeTechniqueId,
                style = techStyle,
                size = 64.dp,
                bit = GbaBits.B,
                hapticsEnabled = hapticsEnabled,
                onToggle = { mask, down ->
                    actionBits = if (down) actionBits or mask else actionBits and mask.inv()
                },
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .offset(x = (-88).dp, y = (-16).dp),
            )

            // Primary orb: Melee Strike / Interact (A)
            SkillOrbButton(
                icon = Icons.Rounded.SportsMma,
                contentDescription = "Attack / Interact",
                accent = SaiyanGold,
                size = 78.dp,
                iconSize = 34.dp,
                bit = GbaBits.A,
                hapticsEnabled = hapticsEnabled,
                onToggle = { mask, down ->
                    actionBits = if (down) actionBits or mask else actionBits and mask.inv()
                },
                modifier = Modifier.align(Alignment.BottomEnd),
            )
        }
    }
}

@Composable
private fun DynamicAnalogThumbstick(
    floating: Boolean,
    hapticsEnabled: Boolean,
    onDirectionChanged: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val view = LocalView.current
    val density = LocalDensity.current
    val outerRadiusPx = with(density) { 58.dp.toPx() }
    val knobRadiusPx = with(density) { 24.dp.toPx() }
    val anchorPaddingX = with(density) { 86.dp.toPx() }
    val anchorPaddingY = with(density) { 86.dp.toPx() }

    var isPressed by remember { mutableStateOf(false) }
    var baseCenter by remember { mutableStateOf<Offset?>(null) }
    var knobOffset by remember { mutableStateOf(Offset.Zero) }
    var activeAngleDeg by remember { mutableFloatStateOf(0f) }
    var activeMagnitude by remember { mutableFloatStateOf(0f) }

    Box(
        modifier = modifier.pointerInput(floating, hapticsEnabled) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                val defaultCenter = Offset(anchorPaddingX, size.height - anchorPaddingY)
                val origin = if (floating) {
                    Offset(
                        x = down.position.x.coerceIn(outerRadiusPx + 8f, size.width - outerRadiusPx - 8f),
                        y = down.position.y.coerceIn(outerRadiusPx + 8f, size.height - outerRadiusPx - 8f),
                    )
                } else {
                    defaultCenter
                }
                baseCenter = origin
                isPressed = true

                fun updateStick(pos: Offset): Int {
                    val dx = pos.x - origin.x
                    val dy = pos.y - origin.y
                    val dist = hypot(dx, dy)
                    val clamped = dist.coerceAtMost(outerRadiusPx)
                    val angleRad = atan2(dy, dx)
                    knobOffset = if (dist > 1f) {
                        Offset(cos(angleRad) * clamped, sin(angleRad) * clamped)
                    } else {
                        Offset.Zero
                    }
                    activeMagnitude = (clamped / outerRadiusPx).coerceIn(0f, 1f)
                    activeAngleDeg = (angleRad * 180f / PI.toFloat())

                    val dead = outerRadiusPx * 0.16f
                    if (dist < dead) return 0
                    val nx = dx / dist
                    val ny = dy / dist
                    var bits = 0
                    if (nx < -0.38f) bits = bits or GbaBits.LEFT
                    if (nx > 0.38f) bits = bits or GbaBits.RIGHT
                    if (ny < -0.38f) bits = bits or GbaBits.UP
                    if (ny > 0.38f) bits = bits or GbaBits.DOWN
                    return bits
                }

                var current = updateStick(down.position)
                onDirectionChanged(current)
                if (hapticsEnabled && current != 0) {
                    view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                }

                while (true) {
                    val event = awaitPointerEvent()
                    val change = event.changes.firstOrNull { it.id == down.id }
                    if (change == null || !change.pressed) {
                        isPressed = false
                        baseCenter = null
                        knobOffset = Offset.Zero
                        activeMagnitude = 0f
                        onDirectionChanged(0)
                        break
                    }
                    val next = updateStick(change.position)
                    if (next != current) {
                        current = next
                        onDirectionChanged(next)
                        if (hapticsEnabled && next != 0) {
                            view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                        }
                    }
                }
            }
        },
    ) {
        Canvas(modifier = Modifier.fillMaxSize()) {
            val defaultCenter = Offset(anchorPaddingX, size.height - anchorPaddingY)
            val center = baseCenter ?: defaultCenter
            val ringAlpha = if (isPressed) 0.72f else 0.24f

            // Subtle glass backdrop disc
            drawCircle(
                brush = Brush.radialGradient(
                    colors = listOf(
                        Color(0xFF0E1630).copy(alpha = if (isPressed) 0.48f else 0.20f),
                        Color(0xFF0A0F20).copy(alpha = if (isPressed) 0.28f else 0.10f),
                    ),
                    center = center,
                    radius = outerRadiusPx,
                ),
                radius = outerRadiusPx,
                center = center,
            )

            // Outer ring
            drawCircle(
                color = Color.White.copy(alpha = ringAlpha * 0.45f),
                radius = outerRadiusPx,
                center = center,
                style = Stroke(width = 1.5.dp.toPx()),
            )

            // Active directional Saiyan Gold arc
            if (isPressed && activeMagnitude > 0.16f) {
                drawArc(
                    color = SaiyanGold.copy(alpha = (0.45f + 0.55f * activeMagnitude).coerceAtMost(1f)),
                    startAngle = activeAngleDeg - 34f,
                    sweepAngle = 68f,
                    useCenter = false,
                    topLeft = Offset(center.x - outerRadiusPx, center.y - outerRadiusPx),
                    size = Size(outerRadiusPx * 2f, outerRadiusPx * 2f),
                    style = Stroke(width = 3.dp.toPx(), cap = StrokeCap.Round),
                )
            }

            // Floating radial thumb puck
            val puckCenter = center + knobOffset
            drawCircle(
                brush = Brush.radialGradient(
                    colors = if (isPressed) {
                        listOf(SaiyanGold.copy(alpha = 0.92f), Color(0xCC223266))
                    } else {
                        listOf(Color.White.copy(alpha = 0.34f), Color(0x441B2952))
                    },
                    center = Offset(puckCenter.x - knobRadiusPx * 0.25f, puckCenter.y - knobRadiusPx * 0.25f),
                    radius = knobRadiusPx * 1.25f,
                ),
                radius = knobRadiusPx,
                center = puckCenter,
            )
            drawCircle(
                color = if (isPressed) SaiyanGold else Color.White.copy(alpha = 0.38f),
                radius = knobRadiusPx,
                center = puckCenter,
                style = Stroke(width = 1.5.dp.toPx()),
            )
        }
    }
}

@Composable
private fun SkillOrbButton(
    icon: ImageVector,
    contentDescription: String,
    accent: Color,
    size: Dp,
    iconSize: Dp,
    bit: Int,
    hapticsEnabled: Boolean,
    onToggle: (Int, Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val view = LocalView.current
    var pressed by remember { mutableStateOf(false) }
    val scale by animateFloatAsState(
        targetValue = if (pressed) 0.90f else 1f,
        animationSpec = spring(stiffness = Spring.StiffnessHigh, dampingRatio = Spring.DampingRatioMediumBouncy),
        label = "orbScale",
    )

    Box(
        contentAlignment = Alignment.Center,
        modifier = modifier
            .size(size)
            .scale(scale)
            .clip(CircleShape)
            .background(
                Brush.radialGradient(
                    colors = if (pressed) {
                        listOf(accent.copy(alpha = 0.85f), Color(0xCC121D40))
                    } else {
                        listOf(accent.copy(alpha = 0.24f), Color(0x880B1228))
                    },
                ),
            )
            .border(
                width = if (pressed) 2.5.dp else 1.5.dp,
                color = accent.copy(alpha = if (pressed) 1f else 0.72f),
                shape = CircleShape,
            )
            .pointerInput(bit, hapticsEnabled) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    pressed = true
                    onToggle(bit, true)
                    if (hapticsEnabled) {
                        view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                    }
                    while (true) {
                        val event = awaitPointerEvent()
                        val change = event.changes.firstOrNull { it.id == down.id }
                        if (change == null || !change.pressed) {
                            pressed = false
                            onToggle(bit, false)
                            break
                        }
                    }
                }
            },
    ) {
        Icon(
            imageVector = icon,
            contentDescription = contentDescription,
            tint = if (pressed) Color.White else accent.copy(alpha = 0.95f),
            modifier = Modifier.size(iconSize),
        )
    }
}

private data class TechniqueOrbStyle(
    val shortLabel: String,
    val accent: Color,
    val core: Color,
    val glyph: TechniqueGlyph,
)

private enum class TechniqueGlyph {
    BEAM,
    TELEPORT,
    SWORD,
    AURA,
    ORB,
}

private fun techniqueOrbStyle(techId: Int): TechniqueOrbStyle = when (techId) {
    1 -> TechniqueOrbStyle("BANSHEE", Color(0xFFE85CF0), Color(0xFFFFC4FF), TechniqueGlyph.ORB)
    2 -> TechniqueOrbStyle("BIG BANG", Color(0xFF60B0FF), Color(0xFFD2F2FF), TechniqueGlyph.ORB)
    3 -> TechniqueOrbStyle("BB KAME", Color(0xFF9C80FF), Color(0xFFE8E0FF), TechniqueGlyph.BEAM)
    4 -> TechniqueOrbStyle("BURNING", Color(0xFFFF7C30), Color(0xFFFFDC98), TechniqueGlyph.ORB)
    5 -> TechniqueOrbStyle("DRGN FIST", Color(0xFFFFC430), Color(0xFFFFF4A8), TechniqueGlyph.AURA)
    6 -> TechniqueOrbStyle("ELEC KAME", Color(0xFFFFD440), Color(0xFFF4FFB4), TechniqueGlyph.BEAM)
    7 -> TechniqueOrbStyle("KI BLAST", Color(0xFFF8C430), Color(0xFFFFF2A0), TechniqueGlyph.ORB)
    8 -> TechniqueOrbStyle("NRG PUNCH", Color(0xFFFF9838), Color(0xFFFFE4A0), TechniqueGlyph.AURA)
    9 -> TechniqueOrbStyle("SWORD", Color(0xFF70E8FF), Color(0xFFE4FCFF), TechniqueGlyph.SWORD)
    10 -> TechniqueOrbStyle("FINAL FLSH", Color(0xFFFFD830), Color(0xFFFFFAB8), TechniqueGlyph.BEAM)
    11 -> TechniqueOrbStyle("FLM KAME", Color(0xFFFF5830), Color(0xFFFFD094), TechniqueGlyph.BEAM)
    12 -> TechniqueOrbStyle("FUSION", Color(0xFFFFA858), Color(0xFFFFECC4), TechniqueGlyph.AURA)
    13 -> TechniqueOrbStyle("GHOST", Color(0xFFD8ECFF), Color(0xFFFFFFFF), TechniqueGlyph.ORB)
    14 -> TechniqueOrbStyle("WARP", Color(0xFF38F0DC), Color(0xFFD0FFF8), TechniqueGlyph.TELEPORT)
    15 -> TechniqueOrbStyle("KAME", Color(0xFF38C4FF), Color(0xFFD8F8FF), TechniqueGlyph.BEAM)
    16 -> TechniqueOrbStyle("KAME", Color(0xFF58D4FF), Color(0xFFE0FAFF), TechniqueGlyph.BEAM)
    17 -> TechniqueOrbStyle("MASENKO", Color(0xFFFFD038), Color(0xFFFFF6B0), TechniqueGlyph.BEAM)
    18, 19 -> TechniqueOrbStyle("SAIYAMAN", Color(0xFF48D870), Color(0xFFD0FFD8), TechniqueGlyph.AURA)
    20, 21, 22 -> TechniqueOrbStyle("SSJ", Color(0xFFFFD830), Color(0xFFFFFCB8), TechniqueGlyph.AURA)
    23 -> TechniqueOrbStyle("VOLLEY", Color(0xFFF080FF), Color(0xFFFFDCFF), TechniqueGlyph.ORB)
    else -> TechniqueOrbStyle("KI", KiCyan, Color(0xFFD8F8FF), TechniqueGlyph.ORB)
}

@Composable
private fun TechniqueSkillOrbButton(
    techId: Int,
    style: TechniqueOrbStyle,
    size: Dp,
    bit: Int,
    hapticsEnabled: Boolean,
    onToggle: (Int, Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val view = LocalView.current
    var pressed by remember { mutableStateOf(false) }
    val scale by animateFloatAsState(
        targetValue = if (pressed) 0.90f else 1f,
        animationSpec = spring(stiffness = Spring.StiffnessHigh, dampingRatio = Spring.DampingRatioMediumBouncy),
        label = "techOrbScale",
    )

    Box(
        contentAlignment = Alignment.Center,
        modifier = modifier
            .size(size)
            .scale(scale)
            .clip(CircleShape)
            .background(
                Brush.radialGradient(
                    colors = if (pressed) {
                        listOf(style.accent.copy(alpha = 0.88f), Color(0xCC121D40))
                    } else {
                        listOf(style.accent.copy(alpha = 0.28f), Color(0x880B1228))
                    },
                ),
            )
            .border(
                width = if (pressed) 2.5.dp else 1.8.dp,
                color = style.accent.copy(alpha = if (pressed) 1f else 0.82f),
                shape = CircleShape,
            )
            .pointerInput(bit, hapticsEnabled) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    pressed = true
                    onToggle(bit, true)
                    if (hapticsEnabled) {
                        view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                    }
                    while (true) {
                        val event = awaitPointerEvent()
                        val change = event.changes.firstOrNull { it.id == down.id }
                        if (change == null || !change.pressed) {
                            pressed = false
                            onToggle(bit, false)
                            break
                        }
                    }
                }
            },
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Canvas(modifier = Modifier.size(28.dp)) {
                val w = this.size.width
                val h = this.size.height
                val cx = w / 2f
                val cy = h / 2f
                val fg = if (pressed) Color.White else style.core
                when (style.glyph) {
                    TechniqueGlyph.BEAM -> {
                        drawCircle(style.accent.copy(alpha = 0.7f), radius = w * 0.26f, center = Offset(w * 0.28f, cy))
                        drawLine(style.accent, Offset(w * 0.28f, cy), Offset(w * 0.92f, cy), strokeWidth = h * 0.34f, cap = StrokeCap.Round)
                        drawLine(fg, Offset(w * 0.26f, cy), Offset(w * 0.90f, cy), strokeWidth = h * 0.14f, cap = StrokeCap.Round)
                        drawCircle(Color.White, radius = w * 0.12f, center = Offset(w * 0.28f, cy))
                    }
                    TechniqueGlyph.TELEPORT -> {
                        drawCircle(style.accent, radius = w * 0.36f, center = Offset(cx, cy), style = Stroke(width = 2.6f))
                        drawLine(fg, Offset(cx, h * 0.08f), Offset(cx, h * 0.92f), strokeWidth = 3f, cap = StrokeCap.Round)
                        drawLine(fg, Offset(w * 0.08f, cy), Offset(w * 0.92f, cy), strokeWidth = 3f, cap = StrokeCap.Round)
                        drawCircle(Color.White, radius = w * 0.13f, center = Offset(cx, cy))
                    }
                    TechniqueGlyph.SWORD -> {
                        drawLine(style.accent, Offset(w * 0.16f, h * 0.84f), Offset(w * 0.86f, h * 0.14f), strokeWidth = 6f, cap = StrokeCap.Round)
                        drawLine(fg, Offset(w * 0.22f, h * 0.78f), Offset(w * 0.84f, h * 0.16f), strokeWidth = 2.6f, cap = StrokeCap.Round)
                        drawLine(Color.White, Offset(w * 0.18f, h * 0.64f), Offset(w * 0.36f, h * 0.82f), strokeWidth = 3f, cap = StrokeCap.Round)
                    }
                    TechniqueGlyph.AURA -> {
                        drawCircle(style.accent.copy(alpha = 0.45f), radius = w * 0.40f, center = Offset(cx, cy))
                        drawLine(style.accent, Offset(cx, h * 0.86f), Offset(cx, h * 0.14f), strokeWidth = 7f, cap = StrokeCap.Round)
                        drawLine(fg, Offset(cx, h * 0.80f), Offset(cx, h * 0.20f), strokeWidth = 3f, cap = StrokeCap.Round)
                        drawLine(fg, Offset(w * 0.28f, h * 0.48f), Offset(cx, h * 0.16f), strokeWidth = 2.8f, cap = StrokeCap.Round)
                        drawLine(fg, Offset(w * 0.72f, h * 0.48f), Offset(cx, h * 0.16f), strokeWidth = 2.8f, cap = StrokeCap.Round)
                    }
                    TechniqueGlyph.ORB -> {
                        drawCircle(style.accent.copy(alpha = 0.45f), radius = w * 0.42f, center = Offset(cx, cy))
                        drawCircle(style.accent, radius = w * 0.28f, center = Offset(cx, cy))
                        drawCircle(fg, radius = w * 0.16f, center = Offset(cx - w * 0.05f, cy - h * 0.05f))
                    }
                }
            }
            if (techId != 0) {
                Text(
                    text = style.shortLabel,
                    color = if (pressed) Color.White else style.core,
                    fontSize = 8.sp,
                    fontWeight = FontWeight.ExtraBold,
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
private fun UtilityDock(
    hapticsEnabled: Boolean,
    onToggleBit: (Int, Boolean) -> Unit,
    onOpenSettings: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        modifier = modifier
            .clip(RoundedCornerShape(22.dp))
            .background(Color(0x990A1024))
            .border(1.dp, Color(0x44FFFFFF), RoundedCornerShape(22.dp))
            .padding(horizontal = 6.dp, vertical = 4.dp),
    ) {
        DockHoldIcon(
            icon = Icons.Rounded.Explore,
            contentDescription = "Scouter / Map",
            bit = GbaBits.SELECT,
            hapticsEnabled = hapticsEnabled,
            onToggle = onToggleBit,
        )
        DockHoldIcon(
            icon = Icons.Rounded.Menu,
            contentDescription = "Character Menu",
            bit = GbaBits.START,
            hapticsEnabled = hapticsEnabled,
            onToggle = onToggleBit,
        )
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .size(36.dp)
                .clip(CircleShape)
                .clickable(onClick = onOpenSettings),
        ) {
            Icon(
                imageVector = Icons.Rounded.Tune,
                contentDescription = "Settings",
                tint = SaiyanGold,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
private fun DockHoldIcon(
    icon: ImageVector,
    contentDescription: String,
    bit: Int,
    hapticsEnabled: Boolean,
    onToggle: (Int, Boolean) -> Unit,
) {
    val view = LocalView.current
    var pressed by remember { mutableStateOf(false) }
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .size(36.dp)
            .clip(CircleShape)
            .background(if (pressed) SaiyanGold.copy(alpha = 0.35f) else Color.Transparent)
            .pointerInput(bit, hapticsEnabled) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    pressed = true
                    onToggle(bit, true)
                    if (hapticsEnabled) {
                        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                    }
                    while (true) {
                        val event = awaitPointerEvent()
                        val change = event.changes.firstOrNull { it.id == down.id }
                        if (change == null || !change.pressed) {
                            pressed = false
                            onToggle(bit, false)
                            break
                        }
                    }
                }
            },
    ) {
        Icon(
            imageVector = icon,
            contentDescription = contentDescription,
            tint = if (pressed) SaiyanGold else Color(0xDDFFFFFF),
            modifier = Modifier.size(20.dp),
        )
    }
}
