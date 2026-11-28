//! Lightweight public SpacetimeDB HTTP/SQL & Reducer client for LogMMO Web (zero secrets).
//!
//! Uses SpacetimeDB's `/v1/identity` to mint a cryptographic per-browser client token, then
//! calls server-side `verify_discord_oauth` so SpacetimeDB itself validates the Discord OAuth2
//! PKCE code directly with Discord before unlocking private cloud saves, co-op, and profiles.

// Gateway URL is injected strictly from a GitHub Actions Secret at build time
// (reversed + base64 obfuscated so no plaintext host ever lives in git or source code).
function decodeBuildGateway(): string {
  const raw = process.env.NEXT_PUBLIC_STDB_GW_B64?.trim() || "";
  if (!raw) return "";
  try {
    const reversed =
      typeof atob === "function" ? atob(raw) : Buffer.from(raw, "base64").toString("utf8");
    return reversed.split("").reverse().join("").replace(/\/+$/, "");
  } catch {
    return "";
  }
}

export const DEFAULT_STDB_HTTP_URL = decodeBuildGateway();
export const STDB_DATABASE_NAME = "logmmo";
export const STDB_URL_STORAGE_KEY = "logmmo_stdb_url";
export const STDB_SESSION_STORAGE_KEY = "logmmo_stdb_session";

export interface StdbSession {
  identity: string;
  token: string;
  discordVerified?: boolean;
  displayName?: string;
}

export interface PublicCoopRoom {
  join_code: string;
  host_name: string;
  room_name: string;
  max_players: number;
  member_count: number;
  created_at: number;
}

export interface LeaderboardEntry {
  display_name: string;
  favorite_fighter: string;
  rank_title: string;
  power_level: number;
  saves_synced: number;
  coop_sessions: number;
  achievement_count: number;
}

export interface MyGamificationProfile {
  display_name: string;
  avatar: string;
  favorite_fighter: string;
  bio: string;
  rank_title: string;
  power_level: number;
  saves_synced: number;
  coop_sessions: number;
  devices_linked: number;
  achievements: string[];
}

export function getActiveStdbUrl(): string {
  if (typeof window === "undefined") return DEFAULT_STDB_HTTP_URL;
  try {
    const saved = window.localStorage.getItem(STDB_URL_STORAGE_KEY)?.trim();
    if (saved && /^https?:\/\/.+/.test(saved)) {
      return saved.replace(/\/+$/, "");
    }
  } catch {
    // ignore storage errors
  }
  return DEFAULT_STDB_HTTP_URL.replace(/\/+$/, "");
}

export function setActiveStdbUrl(url: string): void {
  if (typeof window === "undefined") return;
  const trimmed = url.trim().replace(/\/+$/, "");
  if (!trimmed) {
    window.localStorage.removeItem(STDB_URL_STORAGE_KEY);
  } else {
    window.localStorage.setItem(STDB_URL_STORAGE_KEY, trimmed);
  }
}

export function getStdbSession(): StdbSession | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.localStorage.getItem(STDB_SESSION_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<StdbSession>;
    if (parsed && typeof parsed.identity === "string" && typeof parsed.token === "string") {
      return parsed as StdbSession;
    }
    return null;
  } catch {
    return null;
  }
}

export function saveStdbSession(session: StdbSession): void {
  if (typeof window === "undefined") return;
  window.localStorage.setItem(STDB_SESSION_STORAGE_KEY, JSON.stringify(session));
}

export function clearStdbSession(): void {
  if (typeof window === "undefined") return;
  window.localStorage.removeItem(STDB_SESSION_STORAGE_KEY);
}

/** Ensures this browser has a persistent cryptographic SpacetimeDB identity + JWT token. */
export async function ensureStdbSession(baseUrl = getActiveStdbUrl()): Promise<StdbSession> {
  const existing = getStdbSession();
  if (existing) return existing;

  const res = await fetch(`${baseUrl.replace(/\/+$/, "")}/v1/identity`, {
    method: "POST",
    cache: "no-store",
  });
  if (!res.ok) {
    throw new Error(`Failed to create SpacetimeDB identity (HTTP ${res.status})`);
  }
  const data = (await res.json()) as { identity: string; token: string };
  const session: StdbSession = { identity: data.identity, token: data.token };
  saveStdbSession(session);
  return session;
}

/** Calls a SpacetimeDB reducer or procedure over HTTP with the user's Bearer identity token. */
export async function callStdbEndpoint(
  fnName: string,
  args: unknown[],
  baseUrl = getActiveStdbUrl()
): Promise<unknown> {
  const session = await ensureStdbSession(baseUrl);
  const res = await fetch(
    `${baseUrl.replace(/\/+$/, "")}/v1/database/${STDB_DATABASE_NAME}/call/${fnName}`,
    {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${session.token}`,
      },
      body: JSON.stringify(args),
      cache: "no-store",
    }
  );
  const text = await res.text();
  if (!res.ok) {
    throw new Error(text || `SpacetimeDB ${fnName} failed (HTTP ${res.status})`);
  }
  if (!text) return null;
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}

/** Completes server-side Discord OAuth2 PKCE verification inside SpacetimeDB. */
export async function linkDiscordToSpacetimeDb(
  code: string,
  codeVerifier: string,
  redirectUri: string,
  baseUrl = getActiveStdbUrl()
): Promise<StdbSession> {
  const session = await ensureStdbSession(baseUrl);
  const result = await callStdbEndpoint(
    "verify_discord_oauth",
    [code, codeVerifier, redirectUri],
    baseUrl
  );
  const updated: StdbSession = {
    ...session,
    discordVerified: true,
    displayName:
      typeof result === "object" && result && "global_name" in result
        ? String((result as { global_name?: string }).global_name || "Z-Fighter")
        : session.displayName,
  };
  saveStdbSession(updated);
  return updated;
}

export async function pingStdbServer(baseUrl: string): Promise<{ ok: boolean; latencyMs: number }> {
  const start = performance.now();
  try {
    const res = await fetch(`${baseUrl.replace(/\/+$/, "")}/v1/ping`, {
      method: "GET",
      cache: "no-store",
    });
    return { ok: res.ok, latencyMs: Math.round(performance.now() - start) };
  } catch {
    return { ok: false, latencyMs: Math.round(performance.now() - start) };
  }
}

interface StdbSqlTableResult {
  rows?: unknown[][];
}

async function runStdbSql(
  sql: string,
  baseUrl = getActiveStdbUrl(),
  withAuth = false
): Promise<unknown[][]> {
  const headers: Record<string, string> = { "Content-Type": "text/plain" };
  if (withAuth) {
    const session = getStdbSession();
    if (session) {
      headers.Authorization = `Bearer ${session.token}`;
    }
  }
  const res = await fetch(
    `${baseUrl.replace(/\/+$/, "")}/v1/database/${STDB_DATABASE_NAME}/sql`,
    {
      method: "POST",
      headers,
      body: sql,
      cache: "no-store",
    }
  );
  if (!res.ok) {
    throw new Error(`SpacetimeDB SQL HTTP ${res.status}`);
  }
  const tables = (await res.json()) as StdbSqlTableResult[];
  return tables?.[0]?.rows ?? [];
}

export async function fetchPublicCoopRooms(baseUrl: string): Promise<PublicCoopRoom[]> {
  const rows = await runStdbSql("SELECT * FROM public_coop_rooms", baseUrl, false);
  return rows.map((row) => ({
    join_code: String(row[0] ?? ""),
    host_name: String(row[1] ?? "Host"),
    room_name: String(row[2] ?? "Z-Fighter Party"),
    max_players: Number(row[3] ?? 4),
    member_count: Number(row[4] ?? 1),
    created_at: Number(row[5] ?? 0),
  }));
}

export async function fetchPublicLeaderboard(
  baseUrl = getActiveStdbUrl()
): Promise<LeaderboardEntry[]> {
  const rows = await runStdbSql("SELECT * FROM public_leaderboard", baseUrl, false);
  return rows
    .map((row) => ({
      display_name: String(row[0] ?? "Z-Fighter"),
      favorite_fighter: String(row[1] ?? "Gohan"),
      rank_title: String(row[2] ?? "Earthling"),
      power_level: Number(row[3] ?? 1000),
      saves_synced: Number(row[4] ?? 0),
      coop_sessions: Number(row[5] ?? 0),
      achievement_count: Number(row[6] ?? 0),
    }))
    .sort((a, b) => b.power_level - a.power_level);
}

export async function fetchMyGamificationProfile(
  baseUrl = getActiveStdbUrl()
): Promise<MyGamificationProfile | null> {
  const rows = await runStdbSql("SELECT * FROM my_gamification", baseUrl, true);
  const row = rows[0];
  if (!row) return null;
  return {
    display_name: String(row[0] ?? "Z-Fighter"),
    avatar: String(row[1] ?? ""),
    favorite_fighter: String(row[2] ?? "Gohan"),
    bio: String(row[3] ?? ""),
    rank_title: String(row[4] ?? "Earthling"),
    power_level: Number(row[5] ?? 1000),
    saves_synced: Number(row[6] ?? 0),
    coop_sessions: Number(row[7] ?? 0),
    devices_linked: Number(row[8] ?? 1),
    achievements: Array.isArray(row[9]) ? row[9].map(String) : [],
  };
}

export function buildNativeCoopDeepLink(joinCode: string, stdbUrl?: string): string {
  const params = new URLSearchParams({
    code: joinCode.trim().toUpperCase(),
  });
  if (stdbUrl) {
    params.set("server", stdbUrl);
  }
  return `logmmo://coop/join?${params.toString()}`;
}

export function buildNativeAuthDeepLink(code: string, state: string): string {
  const params = new URLSearchParams({ code, state });
  return `logmmo://auth/callback?${params.toString()}`;
}
