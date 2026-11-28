"use client";

import Link from "next/link";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  CheckCircle2,
  Cpu,
  Download,
  Package,
  Play,
  ShieldCheck,
  Smartphone,
  Trash2,
  Upload,
} from "lucide-react";
import { QrCoopRoomCard } from "@/components/QrCoopRoomCard";
import { WasmPreviewPlayer } from "@/components/WasmPreviewPlayer";
import {
  EXPECTED_SHA1,
  OBB_FILENAME,
  packAndroidObbClientSide,
  type PackedObbResult,
  type RomInfo,
  validateRomFile,
} from "@/lib/logmmoWasm";
import { clearLocalRom, loadLocalRom, saveLocalRom } from "@/lib/romStorage";

export default function PlayWasmPage() {
  const [rom, setRom] = useState<RomInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [scanlines, setScanlines] = useState(true);
  const [dragging, setDragging] = useState(false);
  const [previewActive, setPreviewActive] = useState(false);
  const [packingObb, setPackingObb] = useState(false);
  const [packedObb, setPackedObb] = useState<PackedObbResult | null>(null);
  const viewportSectionRef = useRef<HTMLDivElement | null>(null);

  // Restore locally cached BYOR ROM from IndexedDB so returning PWA / QR-scan users jump right in.
  useEffect(() => {
    let cancelled = false;
    loadLocalRom()
      .then(async (stored) => {
        if (cancelled || !stored) return;
        const file = new File([new Uint8Array(stored.bytes)], stored.name, {
          type: "application/octet-stream",
        });
        const info = await validateRomFile(file);
        if (!cancelled && info.valid) {
          setRom(info);
        }
      })
      .catch(() => {
        // Ignore IndexedDB errors in private browsing modes.
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const handleFile = useCallback(async (file: File) => {
    setError(null);
    setPackedObb(null);
    setPreviewActive(false);
    try {
      const info = await validateRomFile(file);
      if (!info.valid) {
        setError(
          `Expected 8 MiB US Buu's Fury ROM (DBZBUUSFURY / BG3E), got "${info.title}" (${info.code}, ${(
            info.size /
            (1024 * 1024)
          ).toFixed(2)} MiB).`
        );
      } else {
        saveLocalRom(file.name, info.bytes).catch(() => {});
      }
      setRom(info);
    } catch (e) {
      setError(`Could not read ROM: ${e instanceof Error ? e.message : String(e)}`);
    }
  }, []);

  const handleStartPreview = useCallback(() => {
    if (!rom?.valid) return;
    setPreviewActive(true);
    viewportSectionRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
  }, [rom]);

  const handlePackAndDownloadObb = useCallback(async () => {
    if (!rom?.valid || packingObb) return;
    setPackingObb(true);
    setError(null);
    try {
      const result = await packAndroidObbClientSide(rom.bytes, {
        title: rom.title,
        code: rom.code,
        sha1: rom.sha1,
      });
      setPackedObb(result);

      const blob = new Blob([result.obbBytes], { type: "application/octet-stream" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = result.filename;
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 4000);
    } catch (e) {
      setError(`Could not pack Android .obb: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setPackingObb(false);
    }
  }, [rom, packingObb]);

  return (
    <main className="mx-auto max-w-5xl space-y-8 px-4 py-8 sm:px-5 sm:py-10">
      <header className="flex flex-wrap items-end justify-between gap-4">
        <div className="space-y-1.5">
          <div className="inline-flex items-center gap-2 text-xs font-bold uppercase tracking-wider text-amber-400">
            <Cpu className="h-4 w-4" /> WebAssembly Browser Runtime &amp; OBB Packer (BYOR)
          </div>
          <h1 className="text-2xl font-black text-white sm:text-4xl">Play LogMMO in Browser</h1>
          <p className="max-w-2xl text-sm text-slate-300">
            Drop your legally dumped US <code className="text-amber-300">dbz.gba</code> ROM below.
            Verification, 60 FPS preview shell, and Android <code className="text-emerald-300">.obb</code>{" "}
            packing happen 100% locally in your browser. Your ROM is never uploaded.
          </p>
        </div>

        <Link
          href="/download/"
          className="inline-flex min-h-[40px] items-center gap-2 rounded-xl border border-amber-400/40 bg-amber-400/10 px-4 py-2 text-xs font-bold text-amber-300 hover:bg-amber-400/20"
        >
          <Download className="h-4 w-4" /> Get Native 60 FPS App
        </Link>
      </header>

      {/* Mobile QR-Code Co-Op Room Join & PWA Install */}
      <QrCoopRoomCard romReady={Boolean(rom?.valid)} />

      {/* 16:9 HD WASM Preview Shell & Virtual Controls */}
      <div ref={viewportSectionRef}>
        <WasmPreviewPlayer
          rom={rom}
          previewActive={previewActive}
          onStartPreview={handleStartPreview}
          onPackObb={handlePackAndDownloadObb}
          packingObb={packingObb}
          scanlines={scanlines}
          onToggleScanlines={() => setScanlines((v) => !v)}
        />
      </div>

      {/* Client-Side BYOR ROM Drop Zone */}
      <section
        onDragOver={(e) => {
          e.preventDefault();
          setDragging(true);
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={(e) => {
          e.preventDefault();
          setDragging(false);
          const f = e.dataTransfer.files?.[0];
          if (f) handleFile(f);
        }}
        className={`rounded-2xl border-2 border-dashed p-6 text-center transition ${
          dragging
            ? "border-amber-400 bg-amber-400/10"
            : "border-slate-700 bg-slate-900/60 hover:border-amber-400/50"
        }`}
      >
        <Upload className="mx-auto h-8 w-8 text-amber-400" />
        <h2 className="mt-2 text-base font-bold text-white">
          Select or Drop Your Legal US <code className="text-amber-300">dbz.gba</code> ROM
        </h2>
        <p className="mt-1 text-xs text-slate-400">
          Verifies 8 MiB header (<code className="text-slate-300">DBZBUUSFURY / BG3E</code>) and
          SHA-1 (<code className="text-slate-300">{EXPECTED_SHA1.slice(0, 16)}...</code>) locally
          via WASM + Web Crypto API.
        </p>

        <div className="mt-4 flex flex-wrap items-center justify-center gap-3">
          <label className="inline-flex min-h-[44px] cursor-pointer items-center gap-2 rounded-xl bg-gradient-to-b from-amber-400 to-amber-600 px-5 py-2.5 text-sm font-extrabold text-slate-950 hover:brightness-110">
            <Upload className="h-4 w-4" />
            Choose dbz.gba File
            <input
              type="file"
              accept=".gba,application/octet-stream"
              className="hidden"
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) handleFile(f);
              }}
            />
          </label>
          {rom && (
            <button
              type="button"
              onClick={() => {
                setRom(null);
                setError(null);
                setPreviewActive(false);
                setPackedObb(null);
                clearLocalRom().catch(() => {});
              }}
              className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl border border-slate-700 bg-slate-900 px-4 py-2 text-xs font-bold text-slate-300 hover:border-rose-400/50 hover:text-rose-300"
            >
              <Trash2 className="h-4 w-4" /> Clear ROM
            </button>
          )}
        </div>

        {error && (
          <div className="mt-4 rounded-xl border border-rose-500/40 bg-rose-500/10 p-3 text-left text-xs text-rose-200">
            {error}
          </div>
        )}

        {rom && (
          <div className="mt-5 space-y-4 rounded-xl border border-slate-800 bg-slate-950/85 p-4 text-left">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-sm font-bold text-white">
                {rom.valid ? (
                  <CheckCircle2 className="h-4 w-4 text-emerald-400" />
                ) : (
                  <ShieldCheck className="h-4 w-4 text-amber-400" />
                )}
                <span>{rom.name}</span>
              </div>
              {rom.valid && (
                <span className="rounded-full border border-emerald-400/40 bg-emerald-400/10 px-2.5 py-0.5 text-[11px] font-bold text-emerald-300">
                  {rom.wasmValidated ? "Rust WASM Verified" : "Client Verified"}
                </span>
              )}
            </div>

            <div className="grid gap-1 font-mono text-xs text-slate-300 sm:grid-cols-2">
              <div>
                Header: {rom.title} ({rom.code})
              </div>
              <div>Size: {(rom.size / (1024 * 1024)).toFixed(2)} MiB</div>
              <div className="truncate sm:col-span-2">
                SHA-1:{" "}
                <span className={rom.officialSha1Match ? "text-emerald-400" : "text-amber-300"}>
                  {rom.sha1}
                </span>
              </div>
            </div>

            {/* Two Crystal-Clear Post-Validation Action Buttons */}
            {rom.valid && (
              <div className="space-y-3 border-t border-slate-800 pt-4">
                <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                  <span className="font-bold text-amber-300">
                    ROM Ready. Choose how you want to play:
                  </span>
                  <span className="font-mono text-[11px] text-slate-400">
                    WASM Runtime Shell ready for buus-engine hot-swap
                  </span>
                </div>

                <div className="grid gap-3 sm:grid-cols-2">
                  <button
                    type="button"
                    onClick={handleStartPreview}
                    className="flex min-h-[48px] items-center justify-center gap-2 rounded-xl bg-gradient-to-b from-amber-400 to-amber-600 px-5 py-3 text-sm font-extrabold text-slate-950 shadow-lg shadow-amber-500/20 transition hover:brightness-110"
                  >
                    <Play className="h-4 w-4 fill-current" />
                    Start Game Preview (60 FPS)
                  </button>

                  <button
                    type="button"
                    disabled={packingObb}
                    onClick={handlePackAndDownloadObb}
                    className="flex min-h-[48px] items-center justify-center gap-2 rounded-xl border border-emerald-400/60 bg-emerald-500/15 px-5 py-3 text-sm font-extrabold text-emerald-300 transition hover:bg-emerald-500/25 disabled:opacity-60"
                  >
                    <Package className="h-4 w-4" />
                    {packingObb ? "Packing Stored-ZIP .obb..." : "Pack & Download Android .obb"}
                  </button>
                </div>

                {packedObb && (
                  <div className="rounded-xl border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-100">
                    <div className="flex flex-wrap items-center justify-between gap-2 font-bold">
                      <span className="inline-flex items-center gap-1.5 text-emerald-300">
                        <Smartphone className="h-4 w-4" />
                        Packed &amp; Downloaded {packedObb.filename}
                      </span>
                      <span className="font-mono text-[11px] text-emerald-200">
                        {packedObb.entryCount} stored-ZIP entries •{" "}
                        {(packedObb.obbBytes.length / 1024).toFixed(1)} KB •{" "}
                        {packedObb.engineMode === "rust-wasm" ? "Rust WASM CRC-32" : "JS CRC-32"}
                      </span>
                    </div>
                    <p className="mt-1 text-[11px] text-slate-300">
                      On Android, open LogMMO and tap <strong>Import .obb</strong> (or copy{" "}
                      <code className="text-emerald-300">{OBB_FILENAME}</code> into{" "}
                      <code className="text-slate-200">/Android/obb/com.logmmo.client/</code>).
                    </p>
                  </div>
                )}
              </div>
            )}
          </div>
        )}
      </section>
    </main>
  );
}
