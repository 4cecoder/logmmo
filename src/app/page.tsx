"use client";

import Link from "next/link";
import { useState } from "react";
import {
  ArrowRight,
  Bug,
  Cpu,
  Gamepad2,
  Mic,
  ShieldCheck,
  Sparkles,
  Terminal,
  Users,
  Zap,
} from "lucide-react";
import { DownloadGrid } from "@/components/DownloadGrid";
import { type AuraTheme, KiFluidCanvas } from "@/components/KiFluidCanvas";
import { ByorModal, ReportBugModal } from "@/components/Modals";
import { NostalgiaBar } from "@/components/NostalgiaBar";

const STATS = [
  { label: "Frame Rate", value: "60 FPS", sub: "Pure Rust + Bevy 0.20" },
  { label: "On-Device Carver", value: "14,094+", sub: "Assets from 1 .gba ROM" },
  { label: "Co-Op & Saves", value: "Discord", sub: "SpacetimeDB Cloud Sync" },
  { label: "Crossplay", value: "5 Targets", sub: "Android, macOS, Win, Linux, Web" },
];

const LAYERS = [
  {
    icon: Cpu,
    title: "100% On-Device Pure-Rust Cartridge Carver",
    body: "Pick your legally dumped US dbz.gba cartridge once on Android, Desktop, or Web. LogMMO carves all 14,094 maps, sprites, fonts, scripts, portraits, and songs natively in seconds.",
  },
  {
    icon: Users,
    title: "Co-Op Server Autofind & Private Join Codes",
    body: "Host or join LAN/Wi-Fi/Online Z-Fighter parties via /coop/, browse open public rooms, or share 6-character private join codes and Android QR handoffs.",
  },
  {
    icon: ShieldCheck,
    title: "Discord OAuth2, Cloud Saves & Scouter Ranks",
    body: "Server-side Discord verification via SpacetimeDB syncs your 8 KB save.eep across devices while leveling your Scouter Power Level and unlocking community badges on /profile/.",
  },
  {
    icon: Zap,
    title: "1:1 GBA Campaign, 2.5D Flight & Bytecode VM",
    body: "Deterministic ROM script execution, authentic 2.5D Earth World Map flight, all 23 playable techniques, and full Saga 1 to 9 progression at 60 FPS on Bevy 0.20.",
  },
  {
    icon: Sparkles,
    title: "Retina HUD, Scouter & Silent Auto-Updates",
    body: "Custom high-DPI metallic HUD frames, Pause -> Options -> SYSTEM auto-updater with SHA-256 verification, and built-in screenshot bug reporting.",
  },
  {
    icon: Mic,
    title: "LiveKit Room Voice & Prologue Spirit Ghosts",
    body: "Join friends even during Saga 1 Prologue as a translucent spirit ghost, reserve your Z-Fighter slot, and connect to Discord-gated LiveKit room voice chat.",
  },
];

export default function HomePage() {
  const [byorOpen, setByorOpen] = useState(false);
  const [bugOpen, setBugOpen] = useState(false);
  const [auraTheme, setAuraTheme] = useState<AuraTheme>("ssj");
  const [powerLevel, setPowerLevel] = useState(9001);
  const [scanlines, setScanlines] = useState(false);

  return (
    <main className="mx-auto max-w-6xl space-y-10 overflow-x-clip px-4 py-5 sm:space-y-12 sm:px-5 sm:py-10 2xl:max-w-7xl">
      {/* Interactive GBA Scouter & Aura Control Bar */}
      <NostalgiaBar
        powerLevel={powerLevel}
        theme={auraTheme}
        onThemeChange={setAuraTheme}
        scanlines={scanlines}
        onToggleScanlines={() => setScanlines((v) => !v)}
      />

      {/* Layered Cinematic Hero with WebGPU Navier-Stokes Ki Fluid */}
      <section className="relative overflow-hidden rounded-2xl border border-amber-400/35 bg-slate-950/90 shadow-2xl sm:rounded-3xl">
        <div className="relative">
          <img
            src="/logmmo/social_preview_1280x640.png"
            alt="LogMMO 16:9 HD 60 FPS Remaster & Online Engine"
            className="min-h-[210px] w-full object-cover object-center sm:aspect-[2/1]"
          />
          <KiFluidCanvas theme={auraTheme} onPowerLevelChange={setPowerLevel} />
          {scanlines && (
            <div
              className="pointer-events-none absolute inset-0 opacity-35"
              style={{
                backgroundImage:
                  "repeating-linear-gradient(0deg, rgba(0,0,0,0.6) 0px, rgba(0,0,0,0.6) 2px, transparent 2px, transparent 4px)",
              }}
            />
          )}
          <div className="pointer-events-none absolute inset-0 bg-gradient-to-t from-slate-950 via-slate-950/35 to-transparent" />
          <div className="absolute left-3 top-3 inline-flex max-w-[calc(100%-1.5rem)] items-center gap-1.5 rounded-full border border-amber-400/50 bg-slate-950/85 px-3 py-1 text-[11px] font-bold text-amber-300 backdrop-blur sm:left-5 sm:top-5 sm:px-3.5 sm:text-xs">
            <Gamepad2 className="h-3.5 w-3.5 shrink-0" />
            <span className="truncate">Pure Rust Native Engine • Zero Emulator Wrapper</span>
          </div>
        </div>

        <div className="relative mt-0 space-y-6 p-5 sm:-mt-10 sm:p-8 lg:p-10">
          <div className="flex flex-col gap-5 lg:flex-row lg:items-end lg:justify-between">
            <div className="space-y-2">
              <h1 className="text-2xl font-black tracking-tight text-white sm:text-4xl lg:text-5xl">
                Legacy of Goku, Reborn in <span className="text-amber-400">16:9 HD</span>
              </h1>
              <p className="max-w-2xl text-sm leading-relaxed text-slate-300 sm:text-base">
                Play Buu&apos;s Fury natively at 60 FPS across macOS, Windows, Linux / Steam Deck,
                and Android with cross-platform co-op, Retina HUD art, and one-click GitHub Releases
                auto-updates.
              </p>
            </div>
            <div className="flex flex-col gap-2.5 sm:flex-row sm:flex-wrap">
              <Link
                href="/download/"
                className="inline-flex min-h-[44px] w-full items-center justify-center gap-2 rounded-xl bg-gradient-to-b from-amber-400 to-amber-600 px-5 py-3 text-sm font-extrabold text-slate-950 shadow-lg shadow-amber-500/20 hover:brightness-110 sm:w-auto"
              >
                Download Center <ArrowRight className="h-4 w-4" />
              </Link>
              <div className="grid grid-cols-2 gap-2.5 sm:flex">
                <button
                  type="button"
                  onClick={() => setByorOpen(true)}
                  className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-slate-700 bg-slate-900/90 px-4 py-2.5 text-sm font-bold text-white hover:border-amber-400/60"
                >
                  <Terminal className="h-4 w-4 text-amber-400" />
                  BYOR Wizard
                </button>
                <button
                  type="button"
                  onClick={() => setBugOpen(true)}
                  className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-rose-500/40 bg-rose-500/10 px-4 py-2.5 text-sm font-bold text-rose-200 hover:bg-rose-500/20"
                >
                  <Bug className="h-4 w-4" />
                  Report Issue
                </button>
              </div>
            </div>
          </div>

          {/* Floating Scouter Telemetry Strip */}
          <div className="grid grid-cols-2 gap-3 pt-2 sm:grid-cols-4">
            {STATS.map((s) => (
              <div
                key={s.label}
                className="rounded-2xl border border-slate-800 bg-slate-900/80 px-4 py-3"
              >
                <div className="text-[11px] font-semibold uppercase tracking-wider text-slate-400">
                  {s.label}
                </div>
                <div className="mt-0.5 text-xl font-black text-amber-300">{s.value}</div>
                <div className="text-xs text-slate-400">{s.sub}</div>
              </div>
            ))}
          </div>
        </div>
      </section>

      {/* Live 4-Platform Download Grid */}
      <DownloadGrid />

      {/* Layered Feature Architecture */}
      <section className="space-y-5">
        <div className="flex flex-wrap items-end justify-between gap-2">
          <div>
            <h2 className="text-2xl font-black text-white">Engine &amp; Crossplay Architecture</h2>
            <p className="text-sm text-slate-400">
              Built from the ground up in Rust for 1:1 campaign parity and modern online play.
            </p>
          </div>
          <Link
            href="/roadmap/"
            className="inline-flex items-center gap-1.5 text-sm font-bold text-amber-300 hover:underline"
          >
            Explore Full MMO Roadmap <ArrowRight className="h-4 w-4" />
          </Link>
        </div>

        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
          {LAYERS.map((item) => {
            const Icon = item.icon;
            return (
              <div
                key={item.title}
                className="rounded-2xl border border-slate-800 bg-slate-900/65 p-5 transition hover:border-amber-400/40"
              >
                <div className="inline-flex rounded-xl border border-amber-400/30 bg-amber-400/10 p-2.5 text-amber-300">
                  <Icon className="h-5 w-5" />
                </div>
                <h3 className="mt-3 font-bold text-white">{item.title}</h3>
                <p className="mt-1.5 text-sm leading-relaxed text-slate-300">{item.body}</p>
              </div>
            );
          })}
        </div>
      </section>

      {/* Multi-Flow Community & Bug Hub CTA */}
      <section className="grid gap-4 rounded-3xl border border-slate-800 bg-gradient-to-r from-slate-950 via-slate-900 to-slate-950 p-6 sm:grid-cols-2 sm:p-8">
        <div className="space-y-2">
          <h2 className="text-xl font-black text-white">Found a Bug or Want a Feature?</h2>
          <p className="text-sm text-slate-300">
            Press <kbd className="rounded bg-slate-800 px-1.5 py-0.5 text-xs text-amber-300">F2</kbd>{" "}
            in-game to capture live telemetry, or browse and submit directly on our GitHub Issue Hub.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-3 sm:justify-end">
          <Link
            href="/report/"
            className="inline-flex items-center gap-2 rounded-xl border border-amber-400/40 bg-amber-400/10 px-4 py-2.5 text-sm font-bold text-amber-300 hover:bg-amber-400/20"
          >
            <Bug className="h-4 w-4" /> Open Live Issue Hub
          </Link>
          <Link
            href="/setup/"
            className="inline-flex items-center gap-2 rounded-xl border border-slate-700 bg-slate-900 px-4 py-2.5 text-sm font-bold text-white hover:border-amber-400/50"
          >
            BYOR &amp; Co-Op Setup <ArrowRight className="h-4 w-4" />
          </Link>
        </div>
      </section>

      <ByorModal open={byorOpen} onClose={() => setByorOpen(false)} />
      <ReportBugModal open={bugOpen} onClose={() => setBugOpen(false)} />
    </main>
  );
}
