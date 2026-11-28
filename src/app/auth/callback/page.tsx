"use client";

import Link from "next/link";
import { useEffect, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Cloud,
  Download,
  Gamepad2,
  LogOut,
  RefreshCw,
  ShieldCheck,
} from "lucide-react";
import {
  DISCORD_CLIENT_ID,
  DISCORD_GUILD_ID,
  clearDiscordAuth,
  completeDiscordCallback,
  startDiscordLogin,
  type DiscordAuthHandoff,
} from "@/lib/discordAuth";
import { getActiveStdbUrl, linkDiscordToSpacetimeDb } from "@/lib/spacetimedb";

type CallbackViewState =
  | { status: "verifying" }
  | { status: "linked"; auth: DiscordAuthHandoff; alreadyLinked?: boolean }
  | { status: "error"; code: string; message: string }
  | { status: "disconnected" };

function maskToken(value: string): string {
  if (value.length <= 10) return value;
  return `${value.slice(0, 6)}...${value.slice(-4)}`;
}

export default function DiscordAuthCallbackPage() {
  const [view, setView] = useState<CallbackViewState>({ status: "verifying" });
  const [retrying, setRetrying] = useState(false);

  useEffect(() => {
    const result = completeDiscordCallback(window.location.search);

    // Strip OAuth2 query parameters from the URL bar once consumed
    if (window.location.search) {
      window.history.replaceState({}, document.title, window.location.pathname);
    }

    if (result.ok) {
      setView({
        status: "linked",
        auth: result.auth,
        alreadyLinked: result.alreadyLinked,
      });
      // Automatically complete server-side Discord verification against SpacetimeDB
      if (!result.alreadyLinked && getActiveStdbUrl()) {
        void linkDiscordToSpacetimeDb(
          result.auth.code,
          result.auth.codeVerifier,
          result.auth.redirectUri
        ).catch(() => {
          // Non-blocking: user can still pass login to native app or retry on /profile/
        });
      }
    } else {
      setView({
        status: "error",
        code: result.code,
        message: result.message,
      });
    }
  }, []);

  const handleRetry = async () => {
    setRetrying(true);
    try {
      await startDiscordLogin("/play/");
    } catch (err) {
      setRetrying(false);
      setView({
        status: "error",
        code: "crypto_unavailable",
        message: err instanceof Error ? err.message : "Unable to start Discord OAuth2 PKCE flow.",
      });
    }
  };

  const handleDisconnect = () => {
    clearDiscordAuth();
    setView({ status: "disconnected" });
  };

  return (
    <main className="mx-auto max-w-3xl px-5 py-12 sm:py-16">
      {view.status === "verifying" && (
        <section className="rounded-3xl border border-cyan-400/30 bg-slate-900/80 p-8 text-center shadow-2xl shadow-cyan-950/30 backdrop-blur">
          <div className="mx-auto mb-4 flex h-14 w-14 items-center justify-center rounded-2xl border border-cyan-400/40 bg-cyan-400/10 text-cyan-300">
            <RefreshCw className="h-7 w-7 animate-spin" />
          </div>
          <h1 className="text-2xl font-black text-white sm:text-3xl">
            Verifying Discord PKCE Handshake
          </h1>
          <p className="mt-2 text-sm text-slate-300">
            Validating CSRF state and preparing your SpacetimeDB cloud-save handoff...
          </p>
        </section>
      )}

      {view.status === "linked" && (
        <section className="relative overflow-hidden rounded-3xl border border-amber-400/40 bg-gradient-to-br from-slate-900/95 via-slate-950/95 to-cyan-950/50 p-7 shadow-2xl shadow-amber-950/30 sm:p-10">
          <div className="pointer-events-none absolute -right-16 -top-16 h-56 w-56 rounded-full bg-amber-400/15 blur-3xl" />
          <div className="pointer-events-none absolute -bottom-20 -left-16 h-56 w-56 rounded-full bg-cyan-400/15 blur-3xl" />

          <div className="relative space-y-6">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="inline-flex items-center gap-2 rounded-full border border-cyan-400/40 bg-cyan-400/10 px-3.5 py-1 text-xs font-bold uppercase tracking-wider text-cyan-300">
                <ShieldCheck className="h-4 w-4" />
                PKCE S256 Verified
              </div>
              <span className="font-mono text-xs text-slate-400">
                App {DISCORD_CLIENT_ID}
              </span>
            </div>

            <div className="flex items-start gap-4">
              <div className="flex h-14 w-14 shrink-0 items-center justify-center rounded-2xl border border-amber-400/50 bg-amber-400/15 text-amber-300 shadow-lg shadow-amber-500/10">
                <CheckCircle2 className="h-8 w-8" />
              </div>
              <div className="space-y-1.5">
                <h1 className="text-3xl font-black tracking-tight text-white sm:text-4xl">
                  Discord <span className="text-amber-400">Linked</span>
                </h1>
                <p className="text-sm text-slate-300 sm:text-base">
                  Your Discord OAuth2 PKCE handoff is verified and stored locally in{" "}
                  <code className="rounded bg-slate-800/90 px-1.5 py-0.5 text-xs text-cyan-300">
                    logmmo_discord_auth
                  </code>{" "}
                  for SpacetimeDB cloud-save linking and cross-platform identity.
                </p>
              </div>
            </div>

            <div className="grid grid-cols-1 gap-3 rounded-2xl border border-slate-800/90 bg-slate-950/70 p-4 sm:grid-cols-3">
              <div className="space-y-1">
                <div className="flex items-center gap-1.5 text-[11px] font-bold uppercase tracking-wider text-slate-400">
                  <Cloud className="h-3.5 w-3.5 text-cyan-400" />
                  Cloud-Save Handoff
                </div>
                <p className="font-mono text-xs font-semibold text-amber-300">
                  {maskToken(view.auth.code)}
                </p>
              </div>
              <div className="space-y-1">
                <div className="text-[11px] font-bold uppercase tracking-wider text-slate-400">
                  Official Guild
                </div>
                <p className="font-mono text-xs font-semibold text-cyan-300">
                  {DISCORD_GUILD_ID}
                </p>
              </div>
              <div className="space-y-1">
                <div className="text-[11px] font-bold uppercase tracking-wider text-slate-400">
                  Verified At
                </div>
                <p className="font-mono text-xs text-slate-200">
                  {new Date(view.auth.verifiedAt).toLocaleTimeString()}
                </p>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-3 pt-1">
              <Link
                href="/coop/"
                className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl bg-amber-400 px-5 py-2.5 text-sm font-black text-slate-950 shadow-lg shadow-amber-500/20 transition hover:bg-amber-300"
              >
                <Gamepad2 className="h-4 w-4" />
                Browse Co-Op Servers
              </Link>
              <a
                href={`logmmo://auth/callback?code=${encodeURIComponent(view.auth.code)}&state=${encodeURIComponent(view.auth.state)}`}
                className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-emerald-400/50 bg-emerald-400/10 px-5 py-2.5 text-sm font-bold text-emerald-200 transition hover:bg-emerald-400/20"
              >
                <Cloud className="h-4 w-4" />
                Pass Login to App
              </a>
              <Link
                href="/profile/"
                className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-indigo-400/50 bg-indigo-500/15 px-5 py-2.5 text-sm font-bold text-indigo-200 transition hover:bg-indigo-500/25"
              >
                <ShieldCheck className="h-4 w-4" />
                My Profile &amp; Power Level
              </Link>
              <Link
                href="/play/"
                className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-cyan-400/50 bg-cyan-400/10 px-5 py-2.5 text-sm font-bold text-cyan-200 transition hover:bg-cyan-400/20"
              >
                <Gamepad2 className="h-4 w-4" />
                Play in Browser (WASM)
              </Link>
              <Link
                href="/download/"
                className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-slate-700 bg-slate-900/90 px-4 py-2.5 text-sm font-bold text-slate-200 transition hover:border-cyan-400/50"
              >
                <Download className="h-4 w-4" />
                Download
              </Link>
              <button
                type="button"
                onClick={handleDisconnect}
                className="ml-auto inline-flex min-h-[40px] items-center gap-1.5 rounded-xl border border-slate-700 bg-slate-900/90 px-3.5 py-2 text-xs font-bold text-slate-300 transition hover:border-rose-500/50 hover:text-rose-200"
              >
                <LogOut className="h-3.5 w-3.5" />
                Unlink
              </button>
            </div>
          </div>
        </section>
      )}

      {view.status === "error" && (
        <section className="rounded-3xl border border-rose-500/40 bg-slate-900/85 p-7 shadow-2xl sm:p-10">
          <div className="space-y-5">
            <div className="flex items-start gap-4">
              <div className="flex h-12 w-12 shrink-0 items-center justify-center rounded-2xl border border-rose-500/40 bg-rose-500/15 text-rose-300">
                <AlertTriangle className="h-6 w-6" />
              </div>
              <div className="space-y-1.5">
                <p className="font-mono text-xs font-bold uppercase tracking-wider text-rose-300">
                  OAuth2 Callback Error ({view.code})
                </p>
                <h1 className="text-2xl font-black text-white sm:text-3xl">
                  Discord Sign-In Could Not Complete
                </h1>
                <p className="text-sm text-slate-300">{view.message}</p>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-3 pt-1">
              <button
                type="button"
                onClick={handleRetry}
                disabled={retrying}
                className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl bg-amber-400 px-5 py-2.5 text-sm font-black text-slate-950 transition hover:bg-amber-300 disabled:opacity-60"
              >
                <RefreshCw className={`h-4 w-4 ${retrying ? "animate-spin" : ""}`} />
                {retrying ? "Redirecting to Discord..." : "Try Discord Sign In Again"}
              </button>
              <Link
                href="/profile/"
                className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-indigo-400/50 bg-indigo-500/15 px-5 py-2.5 text-sm font-bold text-indigo-200 transition hover:bg-indigo-500/25"
              >
                <ShieldCheck className="h-4 w-4" />
                My Profile &amp; Power Level
              </Link>
              <Link
                href="/play/"
                className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-slate-700 bg-slate-900 px-4 py-2.5 text-sm font-bold text-slate-200 hover:border-cyan-400/50 hover:text-cyan-200"
              >
                <Gamepad2 className="h-4 w-4" />
                Continue to Play
              </Link>
              <Link
                href="/download/"
                className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-slate-700 bg-slate-900 px-4 py-2.5 text-sm font-bold text-slate-200 hover:border-amber-400/50 hover:text-amber-200"
              >
                <Download className="h-4 w-4" />
                Downloads
              </Link>
            </div>
          </div>
        </section>
      )}

      {view.status === "disconnected" && (
        <section className="rounded-3xl border border-slate-800 bg-slate-900/80 p-8 text-center shadow-xl">
          <h1 className="text-2xl font-black text-white sm:text-3xl">Discord Unlinked</h1>
          <p className="mt-2 text-sm text-slate-300">
            Cleared local{" "}
            <code className="rounded bg-slate-800 px-1.5 py-0.5 text-xs text-amber-300">
              logmmo_discord_auth
            </code>{" "}
            handoff data from this browser.
          </p>
          <div className="mt-6 flex flex-wrap items-center justify-center gap-3">
            <button
              type="button"
              onClick={handleRetry}
              disabled={retrying}
              className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl bg-amber-400 px-5 py-2.5 text-sm font-black text-slate-950 transition hover:bg-amber-300 disabled:opacity-60"
            >
              Sign in with Discord
            </button>
            <Link
              href="/play/"
              className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-slate-700 bg-slate-900 px-4 py-2.5 text-sm font-bold text-slate-200 hover:border-cyan-400/50"
            >
              Back to Play
            </Link>
          </div>
        </section>
      )}
    </main>
  );
}
