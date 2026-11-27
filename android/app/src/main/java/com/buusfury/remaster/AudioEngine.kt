package com.buusfury.remaster

import android.content.Context
import android.media.AudioAttributes
import android.media.MediaPlayer
import android.media.SoundPool
import java.io.File
import java.io.FileOutputStream

class AudioEngine(private val context: Context, assetsDir: File) {
    private var musicPlayer: MediaPlayer? = null
    private val soundPool: SoundPool
    private val sfxMap = IntArray(64) { 0 }
    private val musicCacheFile = File(context.cacheDir, "buus_active_song.wav")

    init {
        val attrs = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_GAME)
            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
            .build()
        soundPool = SoundPool.Builder()
            .setMaxStreams(8)
            .setAudioAttributes(attrs)
            .build()

        val sfxDir = File(assetsDir, "audio/sfx")
        for (i in 0 until 64) {
            val file = File(sfxDir, "sfx_%03d.wav".format(i))
            if (file.isFile) {
                sfxMap[i] = soundPool.load(file.absolutePath, 1)
            }
        }
    }

    fun playMasteredMusicWav(wavBytes: ByteArray) {
        runCatching {
            musicPlayer?.stop()
            musicPlayer?.release()
            musicPlayer = null

            FileOutputStream(musicCacheFile).use { it.write(wavBytes) }
            val mp = MediaPlayer().apply {
                setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_GAME)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                        .build()
                )
                setDataSource(musicCacheFile.absolutePath)
                isLooping = true
                prepare()
                start()
            }
            musicPlayer = mp
        }
    }

    fun playSfx(bankId: Int) {
        if (bankId !in sfxMap.indices) return
        val soundId = sfxMap[bankId]
        if (soundId != 0) {
            // Balanced modern gain matching desktop MODERN_SFX_TRIM
            soundPool.play(soundId, 0.34f, 0.34f, 1, 0, 1.0f)
        }
    }

    fun pause() {
        runCatching { musicPlayer?.pause() }
    }

    fun resume() {
        runCatching { musicPlayer?.start() }
    }

    fun release() {
        runCatching {
            musicPlayer?.stop()
            musicPlayer?.release()
        }
        musicPlayer = null
        soundPool.release()
    }
}
