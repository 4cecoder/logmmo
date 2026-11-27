package com.buusfury.remaster

import android.app.Application
import android.net.Uri
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import java.io.File
import java.io.FileOutputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.zip.ZipInputStream

data class LauncherUiState(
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

    companion object {
        val OBB_FILENAME: String
            get() = "main.${BuildConfig.VERSION_CODE}.${BuildConfig.APPLICATION_ID}.obb"
        private const val LEGACY_OBB_FILENAME = "main.100.com.buusfury.remaster.obb"
        private const val ASSET_STAMP = "v100-remaster-1"
    }

    init {
        refresh()
        checkForUpdates()
    }

    fun checkForUpdates() {
        viewModelScope.launch(Dispatchers.IO) {
            val update = runCatching { UpdateManager.checkForUpdate() }.getOrNull()
            if (update != null) {
                _uiState.update { it.copy(availableUpdate = update) }
            }
        }
    }

    fun downloadUpdate(onReadyToInstall: (File) -> Unit) {
        val update = _uiState.value.availableUpdate ?: return
        if (_uiState.value.downloadingUpdate) return
        viewModelScope.launch(Dispatchers.IO) {
            _uiState.update {
                it.copy(
                    downloadingUpdate = true,
                    updateProgress = 0.02f,
                    statusText = "Downloading LogMMO v${update.version}...",
                    errorText = null,
                )
            }
            runCatching {
                UpdateManager.downloadAndVerifyApk(getApplication(), update) { p ->
                    _uiState.update { it.copy(updateProgress = p) }
                }
            }.onSuccess { apkFile ->
                _uiState.update {
                    it.copy(
                        downloadingUpdate = false,
                        updateProgress = 1f,
                        readyUpdateApkPath = apkFile.absolutePath,
                        statusText = "LogMMO v${update.version} verified (SHA-256 OK)!",
                    )
                }
                onReadyToInstall(apkFile)
            }.onFailure { err ->
                _uiState.update {
                    it.copy(
                        downloadingUpdate = false,
                        errorText = "Update failed: ${err.message}",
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
            val ready = stamp.isFile && stamp.readText().trim() == ASSET_STAMP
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
                        else -> "Locate main.100.com.buusfury.remaster.obb to begin."
                    },
                    errorText = null,
                )
            }
            if (!ready && obb != null) {
                extractObb(obb)
            }
        }
    }

    fun importObbUri(uri: Uri) {
        viewModelScope.launch(Dispatchers.IO) {
            val ctx = getApplication<Application>()
            _uiState.update {
                it.copy(extracting = true, progress = 0.05f, statusText = "Importing OBB archive...", errorText = null)
            }
            runCatching {
                val dest = File(ctx.filesDir, OBB_FILENAME)
                val tmp = File(ctx.filesDir, "$OBB_FILENAME.part")
                ctx.contentResolver.openInputStream(uri)?.use { input ->
                    FileOutputStream(tmp).use { output ->
                        input.copyTo(output, bufferSize = 256 * 1024)
                    }
                } ?: error("Could not open selected OBB stream")
                if (dest.exists()) dest.delete()
                tmp.renameTo(dest)
                extractObb(dest)
            }.onFailure { err ->
                _uiState.update {
                    it.copy(extracting = false, errorText = "OBB import failed: ${err.message}")
                }
            }
        }
    }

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

    private fun extractObb(obb: File) {
        _uiState.update {
            it.copy(
                extracting = true,
                progress = 0.1f,
                statusText = "Unpacking OBB assets...",
                errorText = null,
            )
        }
        runCatching {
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
                        val pct = (0.1f + 0.88f * (writtenBytes / totalBytes)).coerceIn(0.1f, 0.98f)
                        _uiState.update { it.copy(progress = pct) }
                    }
                    zis.closeEntry()
                }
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
        }.onFailure { err ->
            _uiState.update {
                it.copy(extracting = false, errorText = "OBB extraction failed: ${err.message}")
            }
        }
    }
}
