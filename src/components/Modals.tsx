"use client";

import { useEffect, useState } from "react";
import { Bug, Check, Copy, ExternalLink, Terminal, X } from "lucide-react";

function useEscapeClose(open: boolean, onClose: () => void) {
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);
}

export function ByorModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [os, setOs] = useState<"macos" | "windows" | "linux" | "android">("macos");
  const [copied, setCopied] = useState(false);
  useEscapeClose(open, onClose);

  if (!open) return null;

  const commands: Record<typeof os, string> = {
    macos: `cargo run --release -p buus-tools -- extract ~/Downloads/dbz.gba "$HOME/Library/Application Support/LogMMO/assets"\nopen /Applications/LogMMO.app`,
    windows: `cargo run --release -p buus-tools -- extract C:\\ROMs\\dbz.gba .\\assets\n.\\LogMMO.exe --assets .\\assets`,
    linux: `cargo run --release -p buus-tools -- extract ~/ROMs/dbz.gba ./assets\n./logmmo --assets ./assets`,
    android: `# 1. Install LogMMO-Android-arm64.apk on your phone\n# 2. Pack or import your legal dbz.gba OBB (main.<versionCode>.com.logmmo.client.obb)\n# 3. Tap Play - future updates install in 1 tap!`,
  };

  const copyCmd = () => {
    navigator.clipboard?.writeText(commands[os]).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    });
  };

  return (
    <div
      onClick={onClose}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-3 backdrop-blur-sm sm:p-4"
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="max-h-[90dvh] w-full max-w-2xl overflow-y-auto rounded-2xl border border-amber-400/40 bg-slate-950 p-5 shadow-2xl sm:p-6"
      >
        <div className="flex items-center justify-between border-b border-slate-800 pb-3">
          <div className="flex items-center gap-2 text-amber-300">
            <Terminal className="h-5 w-5" />
            <h3 className="text-lg font-bold text-white">Bring Your Own ROM (BYOR) Quick Setup</h3>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1.5 text-slate-400 hover:bg-slate-800 hover:text-white"
            aria-label="Close modal"
          >
            <X className="h-5 w-5" />
          </button>
        </div>

        <p className="mt-3 text-sm text-slate-300">
          LogMMO distributes zero copyrighted game assets. Point the extractor at your legally
          dumped US GBA ROM (SHA-1{" "}
          <code className="rounded bg-slate-800 px-1.5 py-0.5 text-xs text-amber-300">
            f1c4b07554d2a3b1ad2f325307051e775ce68087
          </code>
          ):
        </p>

        <div className="mt-4 flex flex-wrap gap-2">
          {(["macos", "windows", "linux", "android"] as const).map((tab) => (
            <button
              key={tab}
              type="button"
              onClick={() => setOs(tab)}
              className={`rounded-lg px-3 py-1.5 text-xs font-bold uppercase tracking-wide transition ${
                os === tab
                  ? "bg-amber-400 text-slate-950"
                  : "border border-slate-700 bg-slate-900 text-slate-300 hover:border-amber-400/50"
              }`}
            >
              {tab}
            </button>
          ))}
        </div>

        <div className="relative mt-4">
          <pre className="overflow-x-auto rounded-xl border border-slate-800 bg-black/80 p-4 pr-12 text-xs text-emerald-300">
            {commands[os]}
          </pre>
          <button
            type="button"
            onClick={copyCmd}
            className="absolute right-2.5 top-2.5 rounded-lg border border-slate-700 bg-slate-900 p-1.5 text-slate-300 hover:text-amber-300"
            title="Copy commands"
          >
            {copied ? <Check className="h-4 w-4 text-emerald-400" /> : <Copy className="h-4 w-4" />}
          </button>
        </div>
      </div>
    </div>
  );
}

export function ReportBugModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [kind, setKind] = useState<"bug" | "enhancement">("bug");
  const [platform, setPlatform] = useState("macOS arm64");
  const [title, setTitle] = useState("");
  const [details, setDetails] = useState("");
  useEscapeClose(open, onClose);

  if (!open) return null;

  const submitToGitHub = () => {
    const issueTitle = title.trim() || `[${platform}] ${kind === "bug" ? "Bug report" : "Feature idea"}`;
    const body = [
      `**Platform:** ${platform}`,
      `**Type:** ${kind}`,
      "",
      "### Details / Steps to Reproduce",
      details.trim() || "_Describe what happened or what you'd like to see._",
      "",
      "_Submitted via LogMMO Web Portal (https://4cecoder.github.io/logmmo/)_",
    ].join("\n");
    const url = `https://github.com/4cecoder/logmmo/issues/new?title=${encodeURIComponent(
      issueTitle
    )}&body=${encodeURIComponent(body)}&labels=${encodeURIComponent(kind)}`;
    window.open(url, "_blank", "noopener,noreferrer");
    onClose();
  };

  return (
    <div
      onClick={onClose}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-3 backdrop-blur-sm sm:p-4"
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="max-h-[90dvh] w-full max-w-xl overflow-y-auto rounded-2xl border border-amber-400/40 bg-slate-950 p-5 shadow-2xl sm:p-6"
      >
        <div className="flex items-center justify-between border-b border-slate-800 pb-3">
          <div className="flex items-center gap-2 text-amber-300">
            <Bug className="h-5 w-5" />
            <h3 className="text-lg font-bold text-white">Report Bug or Request Feature</h3>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1.5 text-slate-400 hover:bg-slate-800 hover:text-white"
            aria-label="Close modal"
          >
            <X className="h-5 w-5" />
          </button>
        </div>

        <div className="mt-4 space-y-3">
          <div className="grid grid-cols-2 gap-2">
            <button
              type="button"
              onClick={() => setKind("bug")}
              className={`rounded-lg py-2 text-xs font-bold uppercase ${
                kind === "bug"
                  ? "bg-rose-500 text-white"
                  : "border border-slate-700 bg-slate-900 text-slate-300"
              }`}
            >
              Bug Report
            </button>
            <button
              type="button"
              onClick={() => setKind("enhancement")}
              className={`rounded-lg py-2 text-xs font-bold uppercase ${
                kind === "enhancement"
                  ? "bg-amber-400 text-slate-950"
                  : "border border-slate-700 bg-slate-900 text-slate-300"
              }`}
            >
              Feature Request
            </button>
          </div>

          <div>
            <label className="block text-xs font-semibold text-slate-400">Platform</label>
            <select
              value={platform}
              onChange={(e) => setPlatform(e.target.value)}
              className="mt-1 w-full rounded-xl border border-slate-700 bg-slate-900 px-3 py-2 text-sm text-white"
            >
              <option>macOS arm64</option>
              <option>Windows x86_64</option>
              <option>Linux / Steam Deck</option>
              <option>Android arm64</option>
            </select>
          </div>

          <div>
            <label className="block text-xs font-semibold text-slate-400">Title</label>
            <input
              type="text"
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              placeholder="e.g. Scouter reticle offset on 16:9 ultrawide"
              className="mt-1 w-full rounded-xl border border-slate-700 bg-slate-900 px-3 py-2 text-sm text-white placeholder:text-slate-500"
            />
          </div>

          <div>
            <label className="block text-xs font-semibold text-slate-400">Details</label>
            <textarea
              rows={4}
              value={details}
              onChange={(e) => setDetails(e.target.value)}
              placeholder="Steps to reproduce, saga/map, or feature idea..."
              className="mt-1 w-full rounded-xl border border-slate-700 bg-slate-900 px-3 py-2 text-sm text-white placeholder:text-slate-500"
            />
          </div>

          <button
            type="button"
            onClick={submitToGitHub}
            className="flex w-full items-center justify-center gap-2 rounded-xl bg-gradient-to-b from-amber-400 to-amber-600 px-4 py-2.5 text-sm font-extrabold text-slate-950 hover:brightness-110"
          >
            Open Pre-Filled GitHub Issue <ExternalLink className="h-4 w-4" />
          </button>
        </div>
      </div>
    </div>
  );
}
