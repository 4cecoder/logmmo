//! Lightweight public SpacetimeDB HTTP/SQL helper for LogMMO Web (zero secrets).
//!
//! Only queries public views (`public_coop_rooms`) over HTTPS. All authenticated mutations
//! (`verify_discord_oauth`, `join_coop_room_by_code`, `upload_cloud_save`) require a verified
//! Discord OAuth2 PKCE session and run server-side inside the `logmmo` SpacetimeDB module.

export const DEFAULT_STDB_HTTP_URL =
  process.env.NEXT_PUBLIC_SPACETIMEDB_URL || "https://beasty.tail125a6c.ts.net:8443";
export const STDB_DATABASE_NAME = "logmmo";
export const STDB_URL_STORAGE_KEY = "logmmo_stdb_url";

export interface PublicCoopRoom {
  join_code: string;
  host_name: string;
  room_name: string;
  max_players: number;
  member_count: number;
  created_at: number;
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
  schema?: { elements?: Array<{ name?: { some?: string } | string }> };
  rows?: unknown[][];
}

export async function fetchPublicCoopRooms(baseUrl: string): Promise<PublicCoopRoom[]> {
  const endpoint = `${baseUrl.replace(/\/+$/, "")}/v1/database/${STDB_DATABASE_NAME}/sql`;
  const res = await fetch(endpoint, {
    method: "POST",
    headers: { "Content-Type": "text/plain" },
    body: "SELECT * FROM public_coop_rooms",
    cache: "no-store",
  });
  if (!res.ok) {
    throw new Error(`SpacetimeDB HTTP ${res.status}`);
  }
  const tables = (await res.json()) as StdbSqlTableResult[];
  const first = tables?.[0];
  if (!first?.rows) return [];

  return first.rows.map((row) => ({
    join_code: String(row[0] ?? ""),
    host_name: String(row[1] ?? "Host"),
    room_name: String(row[2] ?? "Z-Fighter Party"),
    max_players: Number(row[3] ?? 4),
    member_count: Number(row[4] ?? 1),
    created_at: Number(row[5] ?? 0),
  }));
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
