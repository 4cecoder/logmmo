package com.buusfury.remaster

import java.nio.ByteBuffer
import java.nio.ByteOrder

object GbaBits {
    const val A = 1 shl 0
    const val B = 1 shl 1
    const val SELECT = 1 shl 2
    const val START = 1 shl 3
    const val RIGHT = 1 shl 4
    const val LEFT = 1 shl 5
    const val UP = 1 shl 6
    const val DOWN = 1 shl 7
    const val R = 1 shl 8
    const val L = 1 shl 9
}

object BuusNativeBridge {
    const val MAX_WIDTH = 426
    const val MAX_HEIGHT = 240

    init {
        System.loadLibrary("buus_android")
    }

    external fun nativeInit(assetsDir: String, savePath: String): Long
    external fun nativeLastInitError(): String
    external fun nativeStep(handle: Long, inputBits: Int, frameOut: ByteBuffer): Long
    external fun nativeTap(handle: Long, gx: Int, gy: Int): Boolean
    /** 0 = Field, 1 = Menu/SaveSelect/Pause, 2 = Cutscene/Dialogue */
    external fun nativeScreenMode(handle: Long): Int
    /** Active leader Ki technique ID (0..23), or 0 when not on Field. */
    external fun nativeActiveTechnique(handle: Long): Int
    /** Bitmask of consolidated Pause -> Options remaster settings. */
    external fun nativeRemasterOptions(handle: Long): Int
    /** Consumes any pending manual Update tap from Pause -> Options -> SYSTEM. */
    external fun nativeTakeUpdateRequest(handle: Long): Boolean
    /** Tells Rust whether Discord OAuth2 handoff has been completed on this device. */
    external fun nativeSetDiscordLinked(linked: Boolean)
    /** Consumes any pending Discord Auth gate trigger from Multiplayer / Co-Op. */
    external fun nativeTakeCoopAuthRequest(handle: Long): Boolean
    external fun nativeTakeMusicWav(handle: Long): ByteArray?
    external fun nativeDrainSfx(handle: Long): IntArray
    external fun nativeDestroy(handle: Long)

    fun allocateFrameBuffer(): ByteBuffer =
        ByteBuffer.allocateDirect(MAX_WIDTH * MAX_HEIGHT * 4).order(ByteOrder.nativeOrder())
}
