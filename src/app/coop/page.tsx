"use client";

import Link from "next/link";
import { useCallback, useEffect, useState } from "react";
import QRCode from "qrcode";
import {
  Bug,
  CheckCircle2,
  ExternalLink,
  KeyRound,
  Lock,
  Radio,
  RefreshCw,
  Server,
  ShieldCheck,
  Smartphone,
  Users,
} from "lucide-react";
import {
  DISCORD_AUTH_CHANGE_EVENT,
  getDiscordAuth,
  startDiscordLogin,
  type DiscordAuthHandoff,
} from "@/lib/discordAuth";
import {
  DEFAULT_STDB_HTTP_URL,
  buildNativeAuthDeepLink,
  buildNativeCoopDeepLink,
  fetchPublicCoopRooms,
  getActiveStdbUrl,
  pingStdbServer,
  setActiveStdbUrl,
  type PublicCoopRoom,
} from "@/lib/spacetimedb";

export default function CoopServerBrowserPage() {
  const [auth, setAuth] = useState<DiscordAuthHandoff | null>(null);
  const [stdbUrl, setStdbUrl] = useState<string>(DEFAULT_STDB_HTTP_URL);
  const [customUrlInput, setCustomUrlInput] = useState<string>("");
  const [hasCustomOverride, setHasCustomOverride] = useState<boolean>(false);
  const [serverOnline, setServerOnline] = useState<boolean | null>(null);
  const [latencyMs, setLatencyMs] = useState<number | null>(null);
  const [rooms, setRooms] = useState<PublicCoopRoom[]>([]);
  const [loading, setLoading] = useState<boolean>(true);
  const [error, setError] = useState<string | null>(null);

  const [privateCode, setPrivateCode] = useState<string>("");
  const [activeJoinCode, setActiveJoinCode] = useState<string>("");
  const [joinQrUrl, setJoinQrUrl] = useState<string | null>(null);

  const refreshServers = useCallback(async (targetUrl: string) => {
    setLoading(true);
    setError(null);
    const ping = await pingStdbServer(targetUrl);
    setServerOnline(ping.ok);
    setLatencyMs(ping.ok ? ping.latencyMs : null);
    if (!ping.ok) {
      setRooms([]);
      setError("Could not reach the Co-Op directory server yet. Check your connection or switch server URL below.");
      setLoading(false);
      return;
    }
    try {
      const list = await fetchPublicCoopRooms(targetUrl);
      setRooms(list);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to load public co-op rooms.");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    const syncAuth = () => setAuth(getDiscordAuth());
    syncAuth();
    window.addEventListener(DISCORD_AUTH_CHANGE_EVENT, syncAuth);
    window.addEventListener("storage", syncAuth);

    const saved = getActiveStdbUrl();
    setStdbUrl(saved);
    const customOverride = window.localStorage.getItem("logmmo_stdb_url")?.trim() || "";
    setCustomUrlInput(customOverride);
    setHasCustomOverride(Boolean(customOverride));
    void refreshServers(saved);

    // Support ?code=XXXXXX direct invite links
    const params = new URLSearchParams(window.location.search);
    const paramCode = (params.get("code") ?? "")
      .toUpperCase()
      .replace(/[^A-Z0-9]/g, "")
      .slice(0, 6);
    if (paramCode.length === 6) {
      setPrivateCode(paramCode);
      setActiveJoinCode(paramCode);
    }

    return () => {
      window.removeEventListener(DISCORD_AUTH_CHANGE_EVENT, syncAuth);
      window.removeEventListener("storage", syncAuth);
    };
  }, [refreshServers]);

  useEffect(() => {
    if (!activeJoinCode) {
      setJoinQrUrl(null);
      return;
    }
    const deepLink = buildNativeCoopDeepLink(
      activeJoinCode,
      hasCustomOverride ? stdbUrl : undefined
    );
    let cancelled = false;
    QRCode.toDataURL(deepLink, {
      width: 200,
      margin: 2,
      color: { dark: "#0f172a", light: "#ffffff" },
    })
      .then((url) => {
        if (!cancelled) setJoinQrUrl(url);
      })
      .catch(() => {
        if (!cancelled) setJoinQrUrl(null);
      });
    return () => {
      cancelled = true;
    };
  }, [activeJoinCode, stdbUrl]);

  const handleDiscordLogin = async () => {
    await startDiscordLogin("/coop/");
  };

  const handleJoinPrivate = (e: React.FormEvent) => {
    e.preventDefault();
    const cleaned = privateCode.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 6);
    if (cleaned.length !== 6) return;
    setActiveJoinCode(cleaned);
  };

  const handleApplyServerUrl = (e: React.FormEvent) => {
    e.preventDefault();
    setActiveStdbUrl(customUrlInput);
    const next = getActiveStdbUrl();
    setStdbUrl(next);
    setHasCustomOverride(Boolean(customUrlInput.trim()));
    void refreshServers(next);
  };

  return (
    <main className="mx-auto max-w-6xl space-y-8 px-5 py-10 sm:py-14">
      {/* Header */}
      <section className="relative overflow-hidden rounded-3xl border border-amber-400/35 bg-gradient-to-br from-slate-900/95 via-slate-950/95 to-cyan-950/40 p-6 shadow-2xl sm:p-9">
        <div className="flex flex-col gap-6 lg:flex-row lg:items-center lg:justify-between">
          <div className="space-y-2.5">
            <div className="inline-flex items-center gap-2 rounded-full border border-cyan-400/40 bg-cyan-400/10 px-3 py-1 text-xs font-bold uppercase tracking-wider text-cyan-300">
              <Radio className="h-3.5 w-3.5 animate-pulse" />
              Online Co-Op &amp; Server Autofind
            </div>
            <h1 className="text-3xl font-black tracking-tight text-white sm:text-4xl">
              Jump Into <span className="text-amber-400">LogMMO Co-Op</span>
            </h1>
            <p className="max-w-2xl text-sm text-slate-300 sm:text-base">
              Sign in with Discord, autofind open Z-Fighter parties or enter a 6-character private
              join code, and hand off directly to your macOS, Windows, Linux, or Android client.
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-3">
            {auth ? (
              <div className="flex flex-wrap items-center gap-2.5">
                <span className="inline-flex items-center gap-2 rounded-xl border border-emerald-400/40 bg-emerald-400/10 px-4 py-2.5 text-xs font-bold text-emerald-200">
                  <CheckCircle2 className="h-4 w-4 text-emerald-400" />
                  Discord Verified
                </span>
                <a
                  href={buildNativeAuthDeepLink(auth.code, auth.state)}
                  className="inline-flex items-center gap-2 rounded-xl bg-amber-400 px-4 py-2.5 text-xs font-black text-slate-950 shadow-lg shadow-amber-500/20 transition hover:bg-amber-300"
                >
                  <ExternalLink className="h-4 w-4" />
                  Pass Login to App
                </a>
              </div>
            ) : (
              <button
                type="button"
                onClick={handleDiscordLogin}
                className="inline-flex items-center gap-2 rounded-xl bg-indigo-500 px-5 py-3 text-sm font-black text-white shadow-lg shadow-indigo-500/25 transition hover:bg-indigo-400"
              >
                <ShieldCheck className="h-4 w-4" />
                Sign in with Discord to Play Co-Op
              </button>
            )}
            <Link
              href="/report/"
              className="inline-flex items-center gap-2 rounded-xl border border-rose-400/40 bg-rose-500/10 px-4 py-2.5 text-xs font-bold text-rose-200 transition hover:bg-rose-500/20"
            >
              <Bug className="h-4 w-4" />
              Report a Bug
            </Link>
          </div>
        </div>
      </section>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-3">
        {/* Public Server Autofind */}
        <section className="space-y-4 rounded-3xl border border-slate-800 bg-slate-900/75 p-6 lg:col-span-2">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <Server className="h-5 w-5 text-cyan-400" />
              <h2 className="text-lg font-black text-white">Public Co-Op Servers</h2>
              {serverOnline === true && (
                <span className="rounded-full bg-emerald-500/15 px-2.5 py-0.5 font-mono text-[11px] font-bold text-emerald-300">
                  ONLINE {latencyMs !== null ? `(${latencyMs}ms)` : ""}
                </span>
              )}
              {serverOnline === false && (
                <span className="rounded-full bg-rose-500/15 px-2.5 py-0.5 font-mono text-[11px] font-bold text-rose-300">
                  OFFLINE
                </span>
              )}
            </div>
            <button
              type="button"
              onClick={() => void refreshServers(stdbUrl)}
              disabled={loading}
              className="inline-flex items-center gap-1.5 rounded-xl border border-slate-700 bg-slate-950 px-3 py-1.5 text-xs font-bold text-slate-200 transition hover:border-cyan-400/50 hover:text-cyan-200 disabled:opacity-50"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
              Autofind
            </button>
          </div>

          {error && (
            <div className="rounded-2xl border border-amber-500/30 bg-amber-500/10 p-4 text-xs text-amber-200">
              {error}
            </div>
          )}

          {!loading && !error && rooms.length === 0 && (
            <div className="rounded-2xl border border-dashed border-slate-700 bg-slate-950/60 p-8 text-center">
              <Users className="mx-auto mb-3 h-8 w-8 text-slate-500" />
              <p className="text-sm font-bold text-slate-200">No public rooms hosting right now</p>
              <p className="mt-1 text-xs text-slate-400">
                Open LogMMO on macOS or Android, go to{" "}
                <span className="font-mono text-amber-300">Pause -&gt; Options -&gt; CO-OP</span>,
                and start hosting a room to appear here automatically.
              </p>
            </div>
          )}

          <div className="space-y-3">
            {rooms.map((room) => (
              <div
                key={room.join_code}
                className="flex flex-wrap items-center justify-between gap-4 rounded-2xl border border-slate-800 bg-slate-950/80 p-4 transition hover:border-amber-400/40"
              >
                <div className="space-y-1">
                  <div className="flex items-center gap-2">
                    <span className="text-base font-black text-white">{room.room_name}</span>
                    <span className="rounded bg-slate-800 px-2 py-0.5 font-mono text-xs font-bold text-amber-300">
                      {room.join_code}
                    </span>
                  </div>
                  <p className="text-xs text-slate-400">
                    Host: <span className="font-semibold text-slate-200">{room.host_name}</span> |{" "}
                    Players:{" "}
                    <span className="font-mono text-cyan-300">
                      {room.member_count}/{room.max_players}
                    </span>
                  </p>
                </div>

                <div className="flex items-center gap-2">
                  {auth ? (
                    <button
                      type="button"
                      onClick={() => setActiveJoinCode(room.join_code)}
                      className="inline-flex items-center gap-1.5 rounded-xl bg-amber-400 px-4 py-2 text-xs font-black text-slate-950 transition hover:bg-amber-300"
                    >
                      <ExternalLink className="h-3.5 w-3.5" />
                      Join in App
                    </button>
                  ) : (
                    <button
                      type="button"
                      onClick={handleDiscordLogin}
                      className="inline-flex items-center gap-1.5 rounded-xl border border-indigo-400/50 bg-indigo-500/20 px-3.5 py-2 text-xs font-bold text-indigo-200 transition hover:bg-indigo-500/30"
                    >
                      <Lock className="h-3.5 w-3.5" />
                      Sign in to Join
                    </button>
                  )}
                </div>
              </div>
            ))}
          </div>
        </section>

        {/* Private Join Code + Mobile QR Handoff */}
        <section className="space-y-5 rounded-3xl border border-slate-800 bg-slate-900/75 p-6">
          <div className="flex items-center gap-2.5">
            <KeyRound className="h-5 w-5 text-amber-400" />
            <h2 className="text-lg font-black text-white">Private Join Code</h2>
          </div>
          <p className="text-xs text-slate-400">
            Private rooms never appear in the public list. Enter a 6-character code from Discord to
            generate an instant app launch link and Android QR code.
          </p>

          <form onSubmit={handleJoinPrivate} className="space-y-3">
            <input
              type="text"
              value={privateCode}
              onChange={(e) =>
                setPrivateCode(e.target.value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 6))
              }
              placeholder="e.g. KAME42"
              maxLength={6}
              className="w-full rounded-xl border border-slate-700 bg-slate-950 px-4 py-3 text-center font-mono text-lg font-black tracking-[0.25em] text-amber-300 placeholder:tracking-normal placeholder:text-slate-600 focus:border-amber-400 focus:outline-none"
            />
            <button
              type="submit"
              disabled={privateCode.length !== 6}
              className="w-full rounded-xl bg-cyan-400 px-4 py-2.5 text-xs font-black uppercase tracking-wider text-slate-950 transition hover:bg-cyan-300 disabled:opacity-40"
            >
              Prepare App Handoff
            </button>
          </form>

          {activeJoinCode && (
            <div className="space-y-3 rounded-2xl border border-amber-400/40 bg-slate-950/90 p-4 text-center">
              <p className="font-mono text-xs font-bold text-amber-300">
                READY TO JOIN: {activeJoinCode}
              </p>
              {joinQrUrl && (
                <img
                  src={joinQrUrl}
                  alt={`QR code for LogMMO room ${activeJoinCode}`}
                  className="mx-auto h-40 w-40 rounded-xl bg-white p-2"
                />
              )}
              <a
                href={buildNativeCoopDeepLink(
                  activeJoinCode,
                  hasCustomOverride ? stdbUrl : undefined
                )}
                className="inline-flex w-full items-center justify-center gap-2 rounded-xl bg-amber-400 px-4 py-2.5 text-xs font-black text-slate-950 transition hover:bg-amber-300"
              >
                <Smartphone className="h-4 w-4" />
                Open in LogMMO App
              </a>
            </div>
          )}

          <div className="border-t border-slate-800 pt-4">
            <form onSubmit={handleApplyServerUrl} className="space-y-2">
              <label className="block text-[11px] font-bold uppercase tracking-wider text-slate-400">
                Custom Self-Host Override (Optional)
              </label>
              <div className="flex gap-2">
                <input
                  type="url"
                  value={customUrlInput}
                  onChange={(e) => setCustomUrlInput(e.target.value)}
                  placeholder="Default: Official LogMMO Gateway"
                  className="min-w-0 flex-1 rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 font-mono text-[11px] text-slate-200 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
                />
                <button
                  type="submit"
                  className="rounded-lg border border-slate-700 bg-slate-800 px-3 py-1.5 text-[11px] font-bold text-white hover:bg-slate-700"
                >
                  Save
                </button>
              </div>
            </form>
          </div>
        </section>
      </div>
    </main>
  );
}
