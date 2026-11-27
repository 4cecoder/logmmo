"use client";

import { useEffect, useState } from "react";

type PlatformKey = "macos_arm64" | "windows_x86_64" | "linux_x86_64" | "android_arm64";

interface PlatformArtifact {
  url: string;
  sha256: string;
  size_bytes: number;
}

interface ReleaseManifest {
  version: string;
  tag: string;
  published_at: string;
  notes: string;
  platforms: Partial<Record<PlatformKey, PlatformArtifact>>;
}

const PLATFORMS: Array<{
  key: PlatformKey;
  label: string;
  ext: string;
  hint: string;
  fallbackUrl: string;
}> = [
  {
    key: "macos_arm64",
    label: "macOS (Apple Silicon)",
    ext: ".dmg",
    hint: "M1/M2/M3/M4 native arm64",
    fallbackUrl:
      "https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-macOS-arm64.dmg",
  },
  {
    key: "windows_x86_64",
    label: "Windows 64-bit",
    ext: ".zip",
    hint: "Portable x86_64 binary",
    fallbackUrl:
      "https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-Windows-x86_64.zip",
  },
  {
    key: "linux_x86_64",
    label: "Linux / Steam Deck",
    ext: ".tar.gz",
    hint: "Ubuntu, Arch, Fedora, SteamOS",
    fallbackUrl:
      "https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-Linux-x86_64.tar.gz",
  },
  {
    key: "android_arm64",
    label: "Android arm64",
    ext: ".apk",
    hint: "Touch + Gamepad + Auto-Update",
    fallbackUrl:
      "https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-Android-arm64.apk",
  },
];

function detectPlatform(): PlatformKey | null {
  if (typeof navigator === "undefined") return null;
  const ua = navigator.userAgent.toLowerCase();
  if (ua.includes("android")) return "android_arm64";
  if (ua.includes("mac os") || ua.includes("macintosh")) return "macos_arm64";
  if (ua.includes("windows")) return "windows_x86_64";
  if (ua.includes("linux")) return "linux_x86_64";
  return null;
}

function formatSize(bytes?: number): string {
  if (!bytes || bytes <= 0) return "";
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function DownloadGrid() {
  const [manifest, setManifest] = useState<ReleaseManifest | null>(null);
  const [detected, setDetected] = useState<PlatformKey | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  useEffect(() => {
    setDetected(detectPlatform());
    fetch("https://github.com/4cecoder/logmmo/releases/latest/download/latest.json")
      .then((r) => (r.ok ? r.json() : null))
      .then((data: ReleaseManifest | null) => {
        if (data?.version) setManifest(data);
      })
      .catch(() => {});
  }, []);

  const copySha = (key: string, sha: string) => {
    navigator.clipboard?.writeText(sha).then(() => {
      setCopiedKey(key);
      setTimeout(() => setCopiedKey(null), 1800);
    });
  };

  return (
    <section id="downloads" className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-xl font-bold text-white">Download LogMMO</h2>
        <span className="rounded-full border border-amber-400/40 bg-amber-400/10 px-3 py-1 text-xs font-semibold text-amber-300">
          {manifest ? `Latest Release: v${manifest.version}` : "Latest GitHub Release"}
        </span>
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
        {PLATFORMS.map((p) => {
          const art = manifest?.platforms?.[p.key];
          const isPrimary = detected === p.key;
          const href = art?.url ?? p.fallbackUrl;
          const sizeLabel = formatSize(art?.size_bytes);
          return (
            <div
              key={p.key}
              className={`flex flex-col justify-between rounded-2xl border p-4 transition ${
                isPrimary
                  ? "order-first border-amber-400 bg-amber-500/15 shadow-lg shadow-amber-500/10 lg:order-none"
                  : "border-slate-700/80 bg-slate-900/70 hover:border-amber-400/50"
              }`}
            >
              <div>
                <div className="flex items-center justify-between gap-2">
                  <span className="font-bold text-white">{p.label}</span>
                  {isPrimary && (
                    <span className="rounded bg-amber-400 px-1.5 py-0.5 text-[10px] font-extrabold uppercase text-slate-950">
                      Detected
                    </span>
                  )}
                </div>
                <p className="mt-1 text-xs text-slate-400">{p.hint}</p>
              </div>

              <div className="mt-4 space-y-2">
                <a
                  href={href}
                  className="flex min-h-[44px] w-full items-center justify-center rounded-xl bg-gradient-to-b from-amber-400 to-amber-600 px-3 py-2.5 text-center text-sm font-extrabold text-slate-950 transition hover:brightness-110"
                >
                  Download {p.ext} {sizeLabel ? `(${sizeLabel})` : ""}
                </a>
                {art?.sha256 && (
                  <button
                    type="button"
                    onClick={() => copySha(p.key, art.sha256)}
                    className="w-full truncate rounded-lg border border-slate-700/80 bg-slate-950/60 px-2 py-1 text-[10px] font-mono text-slate-400 hover:text-amber-300"
                    title={art.sha256}
                  >
                    {copiedKey === p.key
                      ? "Copied SHA-256!"
                      : `SHA-256: ${art.sha256.slice(0, 14)}...`}
                  </button>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}
