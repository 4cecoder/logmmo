"use client";

import Link from "next/link";
import { useCallback, useEffect, useState } from "react";
import {
  Award,
  CheckCircle2,
  Cloud,
  Flame,
  Gamepad2,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Trophy,
  Upload,
} from "lucide-react";
import {
  DISCORD_AUTH_CHANGE_EVENT,
  getDiscordAuth,
  startDiscordLogin,
  type DiscordAuthHandoff,
} from "@/lib/discordAuth";
import {
  callStdbEndpoint,
  fetchMyGamificationProfile,
  fetchPublicLeaderboard,
  getActiveStdbUrl,
  type LeaderboardEntry,
  type MyGamificationProfile,
} from "@/lib/spacetimedb";

const FIGHTERS = ["Gohan", "Goku", "Vegeta", "Piccolo", "Gotenks", "Trunks"] as const;

const BADGE_LABELS: Record<string, string> = {
  DISCORD_VERIFIED: "Discord Verified",
  FIRST_CLOUD_SYNC: "Cloud Capsule Unlocked",
  CROSS_DEVICE_WARRIOR: "Cross-Device Warrior",
  COOP_HOST: "Party Leader",
  COOP_ALLY: "Z-Fighter Ally",
};

export default function ProfileAndLeaderboardPage() {
  const [auth, setAuth] = useState<DiscordAuthHandoff | null>(null);
  const [profile, setProfile] = useState<MyGamificationProfile | null>(null);
  const [leaderboard, setLeaderboard] = useState<LeaderboardEntry[]>([]);
  const [loading, setLoading] = useState<boolean>(true);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);

  const [favoriteFighter, setFavoriteFighter] = useState<string>("Gohan");
  const [bio, setBio] = useState<string>("");
  const [saving, setSaving] = useState<boolean>(false);

  const loadData = useCallback(async () => {
    setLoading(true);
    const url = getActiveStdbUrl();
    if (!url) {
      setLoading(false);
      return;
    }
    try {
      const [lb, mine] = await Promise.all([
        fetchPublicLeaderboard(url).catch(() => []),
        fetchMyGamificationProfile(url).catch(() => null),
      ]);
      setLeaderboard(lb);
      setProfile(mine);
      if (mine) {
        setFavoriteFighter(mine.favorite_fighter);
        setBio(mine.bio);
      }
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    const syncAuth = () => setAuth(getDiscordAuth());
    syncAuth();
    window.addEventListener(DISCORD_AUTH_CHANGE_EVENT, syncAuth);
    void loadData();
    return () => window.removeEventListener(DISCORD_AUTH_CHANGE_EVENT, syncAuth);
  }, [loadData]);

  const handleSaveCosmetics = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    setStatusMsg(null);
    try {
      await callStdbEndpoint("update_profile_cosmetics", [favoriteFighter, bio, true]);
      setStatusMsg("Profile updated on SpacetimeDB.");
      await loadData();
    } catch (err) {
      setStatusMsg(err instanceof Error ? err.message : "Could not update profile.");
    } finally {
      setSaving(false);
    }
  };

  const handleUploadSaveFile = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    setStatusMsg(null);
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      if (bytes.length !== 8192) {
        setStatusMsg(`Invalid save.eep size (${bytes.length} bytes; expected 8192).`);
        return;
      }
      await callStdbEndpoint("upload_cloud_save", [
        Array.from(bytes),
        "Web Browser",
        "0.1.0-alpha.6",
        0,
      ]);
      setStatusMsg("Cloud save synced! +250 Power Level awarded.");
      await loadData();
    } catch (err) {
      setStatusMsg(err instanceof Error ? err.message : "Cloud save upload failed.");
    }
  };

  return (
    <main className="mx-auto max-w-6xl space-y-8 px-5 py-10 sm:py-14">
      <section className="rounded-3xl border border-amber-400/35 bg-gradient-to-br from-slate-900/95 via-slate-950/95 to-indigo-950/40 p-6 shadow-2xl sm:p-9">
        <div className="flex flex-col gap-5 sm:flex-row sm:items-center sm:justify-between">
          <div className="space-y-2">
            <div className="inline-flex items-center gap-2 rounded-full border border-amber-400/40 bg-amber-400/10 px-3 py-1 text-xs font-bold uppercase tracking-wider text-amber-300">
              <Flame className="h-3.5 w-3.5" />
              Scouter Profile &amp; Cloud Saves
            </div>
            <h1 className="text-3xl font-black text-white sm:text-4xl">
              Z-Fighter <span className="text-amber-400">Profile &amp; Power Level</span>
            </h1>
            <p className="max-w-2xl text-sm text-slate-300">
              Your Discord-verified profile tracks cross-device cloud saves, co-op parties, and
              unlockable DBZ titles on the live community Scouter Leaderboard.
            </p>
          </div>
          {!auth && (
            <button
              type="button"
              onClick={() => void startDiscordLogin("/profile/")}
              className="inline-flex items-center gap-2 rounded-xl bg-indigo-500 px-5 py-3 text-sm font-black text-white shadow-lg shadow-indigo-500/25 transition hover:bg-indigo-400"
            >
              <ShieldCheck className="h-4 w-4" />
              Sign in with Discord
            </button>
          )}
        </div>
      </section>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-3">
        {/* My Profile Card */}
        <section className="space-y-5 rounded-3xl border border-slate-800 bg-slate-900/75 p-6 lg:col-span-2">
          <div className="flex items-center justify-between">
            <h2 className="flex items-center gap-2 text-lg font-black text-white">
              <Sparkles className="h-5 w-5 text-amber-400" />
              Your Fighter Card
            </h2>
            <button
              type="button"
              onClick={() => void loadData()}
              className="inline-flex items-center gap-1.5 rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 text-xs font-bold text-slate-200 hover:border-cyan-400/50"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
              Refresh
            </button>
          </div>

          {profile ? (
            <div className="space-y-5">
              <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                <div className="rounded-2xl border border-amber-400/30 bg-slate-950/90 p-3.5">
                  <p className="text-[11px] font-bold uppercase text-slate-400">Power Level</p>
                  <p className="mt-1 font-mono text-2xl font-black text-amber-300">
                    {profile.power_level.toLocaleString()}
                  </p>
                </div>
                <div className="rounded-2xl border border-cyan-400/30 bg-slate-950/90 p-3.5">
                  <p className="text-[11px] font-bold uppercase text-slate-400">Rank Title</p>
                  <p className="mt-1 text-sm font-black text-cyan-300">{profile.rank_title}</p>
                </div>
                <div className="rounded-2xl border border-slate-800 bg-slate-950/90 p-3.5">
                  <p className="text-[11px] font-bold uppercase text-slate-400">Cloud Saves</p>
                  <p className="mt-1 font-mono text-xl font-black text-white">
                    {profile.saves_synced}
                  </p>
                </div>
                <div className="rounded-2xl border border-slate-800 bg-slate-950/90 p-3.5">
                  <p className="text-[11px] font-bold uppercase text-slate-400">Co-Op Runs</p>
                  <p className="mt-1 font-mono text-xl font-black text-white">
                    {profile.coop_sessions}
                  </p>
                </div>
              </div>

              <div className="flex flex-wrap gap-2">
                {profile.achievements.map((badge) => (
                  <span
                    key={badge}
                    className="inline-flex items-center gap-1.5 rounded-full border border-emerald-400/40 bg-emerald-400/10 px-3 py-1 text-xs font-bold text-emerald-200"
                  >
                    <Award className="h-3.5 w-3.5 text-emerald-400" />
                    {BADGE_LABELS[badge] || badge}
                  </span>
                ))}
              </div>

              <form onSubmit={handleSaveCosmetics} className="space-y-4 border-t border-slate-800 pt-4">
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div>
                    <label className="mb-1.5 block text-xs font-bold uppercase text-slate-400">
                      Favorite Z-Fighter
                    </label>
                    <select
                      value={favoriteFighter}
                      onChange={(e) => setFavoriteFighter(e.target.value)}
                      className="w-full rounded-xl border border-slate-700 bg-slate-950 px-3 py-2.5 text-sm font-bold text-white"
                    >
                      {FIGHTERS.map((f) => (
                        <option key={f} value={f}>
                          {f}
                        </option>
                      ))}
                    </select>
                  </div>
                  <div>
                    <label className="mb-1.5 block text-xs font-bold uppercase text-slate-400">
                      Battle Bio
                    </label>
                    <input
                      type="text"
                      maxLength={120}
                      value={bio}
                      onChange={(e) => setBio(e.target.value)}
                      className="w-full rounded-xl border border-slate-700 bg-slate-950 px-3 py-2.5 text-sm text-white"
                    />
                  </div>
                </div>
                <div className="flex flex-wrap items-center gap-3">
                  <button
                    type="submit"
                    disabled={saving}
                    className="inline-flex items-center gap-2 rounded-xl bg-amber-400 px-4 py-2 text-xs font-black text-slate-950 hover:bg-amber-300 disabled:opacity-50"
                  >
                    <CheckCircle2 className="h-4 w-4" />
                    {saving ? "Saving..." : "Save Profile"}
                  </button>
                  <label className="inline-flex cursor-pointer items-center gap-2 rounded-xl border border-cyan-400/50 bg-cyan-400/10 px-4 py-2 text-xs font-bold text-cyan-200 hover:bg-cyan-400/20">
                    <Upload className="h-4 w-4" />
                    Upload save.eep to Cloud
                    <input
                      type="file"
                      accept=".eep,.sav,application/octet-stream"
                      onChange={handleUploadSaveFile}
                      className="hidden"
                    />
                  </label>
                </div>
              </form>
            </div>
          ) : (
            <div className="rounded-2xl border border-dashed border-slate-700 bg-slate-950/60 p-8 text-center">
              <Cloud className="mx-auto mb-3 h-8 w-8 text-slate-500" />
              <p className="text-sm font-bold text-slate-200">
                Sign in with Discord to link your SpacetimeDB Fighter Profile
              </p>
              <p className="mt-1 text-xs text-slate-400">
                Once linked, your 8 KB save.eep syncs across macOS, Android, and Web automatically.
              </p>
              <div className="mt-4 flex justify-center gap-3">
                <Link
                  href="/coop/"
                  className="inline-flex items-center gap-2 rounded-xl bg-amber-400 px-4 py-2 text-xs font-black text-slate-950"
                >
                  <Gamepad2 className="h-4 w-4" />
                  Go to Co-Op Hub
                </Link>
              </div>
            </div>
          )}

          {statusMsg && (
            <div className="rounded-xl border border-cyan-400/30 bg-cyan-400/10 px-4 py-2.5 text-xs font-semibold text-cyan-200">
              {statusMsg}
            </div>
          )}
        </section>

        {/* Public Scouter Leaderboard */}
        <section className="space-y-4 rounded-3xl border border-slate-800 bg-slate-900/75 p-6">
          <h2 className="flex items-center gap-2 text-lg font-black text-white">
            <Trophy className="h-5 w-5 text-amber-400" />
            Scouter Leaderboard
          </h2>
          {leaderboard.length === 0 ? (
            <p className="text-xs text-slate-400">
              Be the first Z-Fighter on the board by signing in with Discord and syncing a save or
              hosting a Co-Op room.
            </p>
          ) : (
            <div className="space-y-2.5">
              {leaderboard.slice(0, 15).map((entry, idx) => (
                <div
                  key={`${entry.display_name}-${idx}`}
                  className="flex items-center justify-between rounded-xl border border-slate-800 bg-slate-950/80 px-3.5 py-2.5"
                >
                  <div>
                    <p className="text-sm font-black text-white">
                      <span className="mr-2 font-mono text-amber-400">#{idx + 1}</span>
                      {entry.display_name}
                    </p>
                    <p className="text-[11px] text-slate-400">
                      {entry.favorite_fighter} · {entry.rank_title}
                    </p>
                  </div>
                  <div className="text-right">
                    <p className="font-mono text-sm font-black text-amber-300">
                      {entry.power_level.toLocaleString()}
                    </p>
                    <p className="text-[10px] text-slate-500">
                      {entry.achievement_count} badges
                    </p>
                  </div>
                </div>
              ))}
            </div>
          )}
        </section>
      </div>
    </main>
  );
}
