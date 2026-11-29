package com.buusfury.remaster

import android.app.Application
import android.net.Uri
import android.provider.OpenableColumns
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.zip.ZipInputStream

data class LauncherUiState(
    val checkingAssets: Boolean = true,
    val obbFound: Boolean = false,
    val obbPath: String = "",
    val obbSizeMb: Int = 0,
    val assetsReady: Boolean = false,
    val extracting: Boolean = false,
    val progress: Float = 0f,
    val statusText: String = "Checking game data...",
    val saveExists: Boolean = false,
    val saveUpdatedLabel: String = "New Adventure",
    val heroArtPath: String? = null,
    val errorText: String? = null,
    val availableUpdate: AvailableUpdate? = null,
    val downloadingUpdate: Boolean = false,
    val updateProgress: Float = 0f,
    val readyUpdateApkPath: String? = null,
)

class LauncherViewModel(application: Application) : AndroidViewModel(application) {
    private val _uiState = MutableStateFlow(LauncherUiState())
    val uiState: StateFlow<LauncherUiState> = _uiState.asStateFlow()
    private val updateLock = Any()
    private var pendingInstallCallback: ((File) -> Unit)? = null

    companion object {
        val OBB_FILENAME: String
            get() = "main.${BuildConfig.VERSION_CODE}.${BuildConfig.APPLICATION_ID}.obb"
        private const val LEGACY_OBB_FILENAME = "main.100.com.buusfury.remaster.obb"
        private const val ASSET_STAMP = "v100-remaster-3"
        private val REQUIRED_CORE_ASSETS = listOf(
            "title_intro.indexed",
            "fonts/fonts.json",
            "text/strings.json",
            "text/sequences.json",
            "content/rom-content.json",
            "sprites/sprites.json",
            "sprites/pickups/carved_pack.bin",
            "scripts/scripts.json",
            "audio/audio.json",
            "hud/hud.json",
            "ui/pause/icons/tab_left.png",
        )
    }

    init {
        refresh()
        checkForUpdates()
    }

    fun checkForUpdates() {
        viewModelScope.launch(Dispatchers.IO) {
            while (true) {
                val update = runCatching { UpdateManager.checkForUpdate() }.getOrNull()
                if (update != null) {
                    _uiState.update { it.copy(availableUpdate = update) }
                    prestageUpdate(update, userInitiated = false)
                }
                kotlinx.coroutines.delay(5 * 60 * 1000L)
            }
        }
    }

    fun installOrDownloadUpdate(onReadyToInstall: (File) -> Unit) {
        val update: AvailableUpdate
        val immediateFile: File?
        val alreadyDownloading: Boolean
        synchronized(updateLock) {
            val state = _uiState.value
            update = state.availableUpdate ?: return
            val staged = state.readyUpdateApkPath?.let(::File)?.takeIf { it.isFile }
            if (staged != null) {
                immediateFile = staged
                alreadyDownloading = false
            } else {
                immediateFile = null
                _uiState.update { it.copy(readyUpdateApkPath = null) }
                pendingInstallCallback = onReadyToInstall
                alreadyDownloading = state.downloadingUpdate
            }
        }
        if (immediateFile != null) {
            onReadyToInstall(immediateFile)
            return
        }
        if (alreadyDownloading) {
            _uiState.update { it.copy(statusText = "Finishing LogMMO v${update.version}...") }
            return
        }
        viewModelScope.launch(Dispatchers.IO) {
            prestageUpdate(update, userInitiated = true)
        }
    }

    fun downloadUpdate(onReadyToInstall: (File) -> Unit) = installOrDownloadUpdate(onReadyToInstall)

    private fun prestageUpdate(update: AvailableUpdate, userInitiated: Boolean) {
        val ctx = getApplication<Application>()
        UpdateManager.cachedVerifiedApk(ctx, update)?.let { cachedApk ->
            val pending = synchronized(updateLock) {
                _uiState.update {
                    it.copy(
                        downloadingUpdate = false,
                        updateProgress = 1f,
                        readyUpdateApkPath = cachedApk.absolutePath,
                    )
                }
                val cb = pendingInstallCallback
                pendingInstallCallback = null
                cb
            }
            pending?.invoke(cachedApk)
            return
        }

        _uiState.update { state ->
            state.copy(
                downloadingUpdate = true,
                updateProgress = 0.02f,
                readyUpdateApkPath = null,
                statusText = if (userInitiated) "Downloading LogMMO v${update.version}..." else state.statusText,
                errorText = if (userInitiated) null else state.errorText,
            )
        }
        runCatching {
            UpdateManager.downloadAndVerifyApk(ctx, update) { p ->
                _uiState.update { it.copy(updateProgress = p) }
            }
        }.onSuccess { apkFile ->
            val pending = synchronized(updateLock) {
                _uiState.update { state ->
                    state.copy(
                        downloadingUpdate = false,
                        updateProgress = 1f,
                        readyUpdateApkPath = apkFile.absolutePath,
                        statusText = if (userInitiated) {
                            "LogMMO v${update.version} verified (SHA-256 OK)!"
                        } else {
                            state.statusText
                        },
                    )
                }
                val cb = pendingInstallCallback
                pendingInstallCallback = null
                cb
            }
            pending?.invoke(apkFile)
        }.onFailure { err ->
            synchronized(updateLock) {
                val hadPending = pendingInstallCallback != null
                pendingInstallCallback = null
                _uiState.update { state ->
                    state.copy(
                        downloadingUpdate = false,
                        updateProgress = 0f,
                        readyUpdateApkPath = null,
                        errorText = if (userInitiated || hadPending) "Update failed: ${err.message}" else state.errorText,
                    )
                }
            }
        }
    }

    fun assetsDir(): File = File(getApplication<Application>().filesDir, "assets")
    fun saveFile(): File = File(getApplication<Application>().filesDir, "save.eep")

    private fun findObbFile(): File? {
        val ctx = getApplication<Application>()
        val dirs = linkedSetOf<File>().apply {
            ctx.obbDir?.let { add(it) }
            ctx.getExternalFilesDir(null)?.let { add(it) }
            add(ctx.filesDir)
        }
        for (dir in dirs) {
            if (!dir.exists()) continue
            val exact = File(dir, OBB_FILENAME)
            if (exact.isFile && exact.length() > 1024) return exact
            val legacy = File(dir, LEGACY_OBB_FILENAME)
            if (legacy.isFile && legacy.length() > 1024) return legacy
            dir.listFiles()?.firstOrNull { f ->
                f.isFile && f.name.endsWith(".obb") &&
                    (f.name.contains("logmmo") || f.name.contains("buusfury")) &&
                    f.length() > 1024
            }?.let { return it }
        }
        return null
    }

    fun refresh() {
        viewModelScope.launch(Dispatchers.IO) {
            val stamp = File(assetsDir(), ".extracted_stamp")
            val ready = stamp.isFile &&
                stamp.readText().trim() == ASSET_STAMP &&
                REQUIRED_CORE_ASSETS.all { rel -> File(assetsDir(), rel).isFile }
            val obb = findObbFile()
            val save = saveFile()
            val hasSave = save.isFile && save.length() >= 8192
            val saveLabel = if (hasSave) {
                SimpleDateFormat("MMM d, h:mm a", Locale.US).format(Date(save.lastModified()))
            } else {
                "New Adventure"
            }
            val heroFile = File(assetsDir(), "ui/custom_title_bg.png")
            val heroPath = if (heroFile.isFile) heroFile.absolutePath else null
            _uiState.update {
                it.copy(
                    checkingAssets = false,
                    obbFound = obb != null,
                    obbPath = obb?.absolutePath ?: "",
                    obbSizeMb = ((obb?.length() ?: 0L) / (1024L * 1024L)).toInt(),
                    assetsReady = ready,
                    saveExists = hasSave,
                    saveUpdatedLabel = saveLabel,
                    heroArtPath = heroPath,
                    statusText = when {
                        ready -> "Ready to play"
                        obb != null -> "Powering up game assets..."
                        else -> "Pick your Buu's Fury .gba cartridge to begin."
                    },
                    errorText = null,
                )
            }
            if (!ready && obb != null) {
                extractObb(obb)
            }
        }
    }

    private fun queryDisplayName(uri: Uri): String {
        val ctx = getApplication<Application>()
        ctx.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0) {
                    cursor.getString(idx)?.let { return it }
                }
            }
        }
        return uri.lastPathSegment ?: ""
    }

    private fun looksLikeZipFile(uri: Uri, displayName: String): Boolean {
        if (displayName.endsWith(".obb", ignoreCase = true)) return true
        val ctx = getApplication<Application>()
        val header = ByteArray(4)
        val read = ctx.contentResolver.openInputStream(uri)?.use { it.read(header) } ?: 0
        return read == 4 &&
            header[0] == 0x50.toByte() &&
            header[1] == 0x4B.toByte() &&
            header[2] == 0x03.toByte() &&
            header[3] == 0x04.toByte()
    }

    private fun readRomBytesBounded(uri: Uri, maxBytes: Int = 32 * 1024 * 1024): ByteArray {
        val ctx = getApplication<Application>()
        val out = ByteArrayOutputStream(8 * 1024 * 1024)
        val buf = ByteArray(256 * 1024)
        ctx.contentResolver.openInputStream(uri)?.use { input ->
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                if (out.size() + n > maxBytes) {
                    error("That file is too large to be a GBA cartridge (expected an 8 MB .gba file).")
                }
                out.write(buf, 0, n)
            }
        } ?: error("Could not open the selected file.")
        return out.toByteArray()
    }

    private fun verifyZipHasEntries(file: File) {
        var entryCount = 0
        ZipInputStream(file.inputStream().buffered(256 * 1024)).use { zis ->
            while (zis.nextEntry != null) {
                entryCount++
                zis.closeEntry()
            }
        }
        if (entryCount == 0) {
            error("Selected .obb file is not a valid archive.")
        }
    }

    fun importCartridgeUri(
        uri: Uri,
        autoLaunchOnReady: Boolean = false,
        onReadyToPlay: (() -> Unit)? = null,
    ) {
        viewModelScope.launch(Dispatchers.IO) {
            val ctx = getApplication<Application>()
            val dest = File(ctx.filesDir, OBB_FILENAME)
            val displayName = queryDisplayName(uri)
            val isObb = runCatching { looksLikeZipFile(uri, displayName) }.getOrDefault(false)

            _uiState.update {
                it.copy(
                    extracting = true,
                    progress = 0.08f,
                    statusText = if (isObb) "Verifying & importing OBB..." else "Verifying & packing cartridge...",
                    errorText = null,
                )
            }

            runCatching {
                if (isObb) {
                    val tmp = File(ctx.filesDir, "$OBB_FILENAME.part")
                    ctx.contentResolver.openInputStream(uri)?.use { input ->
                        FileOutputStream(tmp).use { output ->
                            input.copyTo(output, bufferSize = 256 * 1024)
                        }
                    } ?: error("Could not open selected OBB stream.")
                    runCatching { verifyZipHasEntries(tmp) }.onFailure { err ->
                        tmp.delete()
                        throw err
                    }
                    if (dest.exists()) dest.delete()
                    if (!tmp.renameTo(dest)) {
                        tmp.delete()
                        error("Could not save OBB archive to app storage.")
                    }
                } else {
                    val romBytes = readRomBytesBounded(uri)
                    val progressJob = viewModelScope.launch(Dispatchers.IO) {
                        while (true) {
                            val pct = runCatching { MainActivity.nativeCarveProgress() }.getOrDefault(0f)
                            val msg = runCatching { MainActivity.nativeCarveStatus() }.getOrDefault("")
                            if (msg.isNotEmpty() || pct > 0f) {
                                _uiState.update {
                                    it.copy(
                                        progress = (0.05f + pct * 0.70f).coerceIn(0.05f, 0.78f),
                                        statusText = msg.ifEmpty { "Carving GBA cartridge assets..." },
                                    )
                                }
                            }
                            kotlinx.coroutines.delay(100)
                        }
                    }
                    val result = try {
                        MainActivity.nativePackGbaRomToObb(romBytes, dest.absolutePath)
                    } finally {
                        progressJob.cancel()
                    }
                    if (!result.startsWith("OK:")) {
                        val reason = result.removePrefix("ERR:").trim()
                            .ifEmpty { "Could not verify your .gba cartridge file." }
                        error(reason)
                    }
                }
                extractObb(dest)
            }.onSuccess { extractedOk ->
                if (extractedOk && autoLaunchOnReady) {
                    onReadyToPlay?.invoke()
                }
            }.onFailure { err ->
                _uiState.update {
                    it.copy(
                        extracting = false,
                        progress = 0f,
                        errorText = err.message ?: "Could not set up cartridge.",
                    )
                }
            }
        }
    }

    fun importObbUri(uri: Uri) = importCartridgeUri(uri, autoLaunchOnReady = false)

    fun importSaveUri(uri: Uri) {
        viewModelScope.launch(Dispatchers.IO) {
            val ctx = getApplication<Application>()
            runCatching {
                ctx.contentResolver.openInputStream(uri)?.use { input ->
                    FileOutputStream(saveFile()).use { output -> input.copyTo(output) }
                } ?: error("Could not read save file")
            }.onSuccess {
                _uiState.update { it.copy(saveExists = true, statusText = "Imported save.eep successfully.") }
            }.onFailure { err ->
                _uiState.update { it.copy(errorText = "Save import failed: ${err.message}") }
            }
        }
    }

    private fun extractObb(obb: File): Boolean {
        _uiState.update {
            it.copy(
                extracting = true,
                progress = 0.35f,
                statusText = "Unpacking game assets...",
                errorText = null,
            )
        }
        return runCatching {
            val outRoot = assetsDir()
            outRoot.mkdirs()
            val totalBytes = obb.length().coerceAtLeast(1L).toFloat()
            var writtenBytes = 0L
            val buf = ByteArray(128 * 1024)
            ZipInputStream(obb.inputStream().buffered(256 * 1024)).use { zis ->
                while (true) {
                    val entry = zis.nextEntry ?: break
                    val target = File(outRoot, entry.name)
                    if (!target.canonicalPath.startsWith(outRoot.canonicalPath)) {
                        zis.closeEntry()
                        continue
                    }
                    if (entry.isDirectory) {
                        target.mkdirs()
                    } else {
                        target.parentFile?.mkdirs()
                        FileOutputStream(target).use { fos ->
                            while (true) {
                                val read = zis.read(buf)
                                if (read <= 0) break
                                fos.write(buf, 0, read)
                                writtenBytes += read
                            }
                        }
                        val pct = (0.35f + 0.63f * (writtenBytes / totalBytes)).coerceIn(0.35f, 0.98f)
                        _uiState.update { it.copy(progress = pct) }
                    }
                    zis.closeEntry()
                }
            }
            val missing = REQUIRED_CORE_ASSETS.filterNot { rel -> File(outRoot, rel).isFile }
            if (missing.isNotEmpty()) {
                File(outRoot, ".extracted_stamp").delete()
                if (obb.parentFile == getApplication<Application>().filesDir) {
                    obb.delete()
                }
                _uiState.update {
                    it.copy(
                        obbFound = false,
                        obbPath = "",
                        obbSizeMb = 0,
                        assetsReady = false,
                        extracting = false,
                        progress = 0f,
                        statusText = "Older cartridge pack detected. Tap below to pick your .gba cartridge and carve all assets.",
                        errorText = null,
                    )
                }
                return@runCatching false
            }
            File(outRoot, ".extracted_stamp").writeText(ASSET_STAMP)
            val heroFile = File(outRoot, "ui/custom_title_bg.png")
            _uiState.update {
                it.copy(
                    obbFound = true,
                    obbPath = obb.absolutePath,
                    obbSizeMb = (obb.length() / (1024L * 1024L)).toInt(),
                    assetsReady = true,
                    extracting = false,
                    progress = 1f,
                    heroArtPath = if (heroFile.isFile) heroFile.absolutePath else null,
                    statusText = "Ready to play",
                )
            }
            true
        }.getOrElse { err ->
            _uiState.update {
                it.copy(extracting = false, errorText = "OBB extraction failed: ${err.message}")
            }
            false
        }
    }
}
