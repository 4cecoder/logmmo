export const DISCORD_CLIENT_ID = "1576004929368367124";
export const DISCORD_GUILD_ID = "1576004503369416734";
export const DISCORD_INVITE_URL = "https://discord.gg/PYF7EezEge";
export const DISCORD_REDIRECT_URI = "https://4cecoder.github.io/logmmo/auth/callback/";
export const DISCORD_OAUTH_AUTHORIZE_URL = "https://discord.com/oauth2/authorize";
export const DISCORD_OAUTH_SCOPE = "identify";

export const DISCORD_AUTH_STORAGE_KEY = "logmmo_discord_auth";
export const DISCORD_PKCE_SESSION_KEY = "logmmo_discord_pkce_session";
export const DISCORD_AUTH_CHANGE_EVENT = "logmmo:discord-auth-changed";

export interface DiscordPkceSession {
  codeVerifier: string;
  state: string;
  redirectUri: string;
  returnTo: string;
  createdAt: string;
}

export interface DiscordAuthHandoff {
  provider: "discord";
  clientId: string;
  guildId: string;
  redirectUri: string;
  scope: string;
  code: string;
  codeVerifier: string;
  codeChallengeMethod: "S256";
  state: string;
  verifiedAt: string;
  status: "pkce_verified";
}

export type DiscordCallbackResult =
  | { ok: true; auth: DiscordAuthHandoff; alreadyLinked?: boolean }
  | { ok: false; code: string; message: string };

function base64UrlEncode(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

function generateRandomToken(byteLength: number): string {
  const bytes = new Uint8Array(byteLength);
  window.crypto.getRandomValues(bytes);
  return base64UrlEncode(bytes);
}

async function computeS256Challenge(verifier: string): Promise<string> {
  const encoded = new TextEncoder().encode(verifier);
  const digest = await window.crypto.subtle.digest("SHA-256", encoded);
  return base64UrlEncode(new Uint8Array(digest));
}

function constantTimeEqual(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i += 1) {
    diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  }
  return diff === 0;
}

function notifyAuthChange(): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent(DISCORD_AUTH_CHANGE_EVENT));
}

export function getDiscordAuth(): DiscordAuthHandoff | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.localStorage.getItem(DISCORD_AUTH_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<DiscordAuthHandoff>;
    if (
      parsed &&
      parsed.provider === "discord" &&
      typeof parsed.code === "string" &&
      typeof parsed.codeVerifier === "string" &&
      typeof parsed.state === "string"
    ) {
      return parsed as DiscordAuthHandoff;
    }
    return null;
  } catch {
    return null;
  }
}

export function saveDiscordAuth(payload: DiscordAuthHandoff): void {
  if (typeof window === "undefined") return;
  window.localStorage.setItem(DISCORD_AUTH_STORAGE_KEY, JSON.stringify(payload));
  notifyAuthChange();
}

export function clearDiscordAuth(): void {
  if (typeof window === "undefined") return;
  window.localStorage.removeItem(DISCORD_AUTH_STORAGE_KEY);
  window.sessionStorage.removeItem(DISCORD_PKCE_SESSION_KEY);
  notifyAuthChange();
}

function readPkceSession(): DiscordPkceSession | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = window.sessionStorage.getItem(DISCORD_PKCE_SESSION_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<DiscordPkceSession>;
    if (
      parsed &&
      typeof parsed.codeVerifier === "string" &&
      typeof parsed.state === "string" &&
      typeof parsed.redirectUri === "string"
    ) {
      return parsed as DiscordPkceSession;
    }
    return null;
  } catch {
    return null;
  }
}

export async function startDiscordLogin(returnTo?: string): Promise<void> {
  if (typeof window === "undefined" || !window.crypto?.subtle) {
    throw new Error("Web Crypto API is required for Discord OAuth2 PKCE.");
  }

  const codeVerifier = generateRandomToken(64);
  const codeChallenge = await computeS256Challenge(codeVerifier);
  const state = generateRandomToken(32);

  const session: DiscordPkceSession = {
    codeVerifier,
    state,
    redirectUri: DISCORD_REDIRECT_URI,
    returnTo: returnTo || window.location.pathname || "/",
    createdAt: new Date().toISOString(),
  };

  window.sessionStorage.setItem(DISCORD_PKCE_SESSION_KEY, JSON.stringify(session));

  const params = new URLSearchParams({
    client_id: DISCORD_CLIENT_ID,
    response_type: "code",
    redirect_uri: DISCORD_REDIRECT_URI,
    scope: DISCORD_OAUTH_SCOPE,
    state,
    code_challenge: codeChallenge,
    code_challenge_method: "S256",
  });

  window.location.assign(`${DISCORD_OAUTH_AUTHORIZE_URL}?${params.toString()}`);
}

export function completeDiscordCallback(search: string): DiscordCallbackResult {
  const params = new URLSearchParams(search);
  const error = params.get("error");
  const errorDescription = params.get("error_description");
  const code = params.get("code");
  const state = params.get("state");

  if (error) {
    window.sessionStorage.removeItem(DISCORD_PKCE_SESSION_KEY);
    return {
      ok: false,
      code: error,
      message:
        errorDescription ||
        (error === "access_denied"
          ? "Discord authorization was cancelled before linking completed."
          : `Discord returned OAuth2 error: ${error}`),
    };
  }

  // Handle direct visits to /auth/callback/ when already linked
  if (!code && !state) {
    const existing = getDiscordAuth();
    if (existing) {
      return { ok: true, auth: existing, alreadyLinked: true };
    }
    return {
      ok: false,
      code: "missing_params",
      message: "No Discord authorization code was found in the callback URL.",
    };
  }

  if (!code || !state) {
    return {
      ok: false,
      code: "incomplete_callback",
      message: "Discord callback is missing either the authorization code or CSRF state.",
    };
  }

  // Idempotency guard for React StrictMode double-invocation on the same callback
  const existing = getDiscordAuth();
  if (existing && constantTimeEqual(existing.code, code) && constantTimeEqual(existing.state, state)) {
    return { ok: true, auth: existing };
  }

  const session = readPkceSession();
  if (!session) {
    return {
      ok: false,
      code: "missing_pkce_session",
      message:
        "PKCE session expired or was opened in a different tab. Start Discord sign-in again from this browser tab.",
    };
  }

  if (!constantTimeEqual(session.state, state)) {
    window.sessionStorage.removeItem(DISCORD_PKCE_SESSION_KEY);
    return {
      ok: false,
      code: "state_mismatch",
      message: "CSRF state verification failed. For your security, this sign-in attempt was rejected.",
    };
  }

  const handoff: DiscordAuthHandoff = {
    provider: "discord",
    clientId: DISCORD_CLIENT_ID,
    guildId: DISCORD_GUILD_ID,
    redirectUri: session.redirectUri,
    scope: DISCORD_OAUTH_SCOPE,
    code,
    codeVerifier: session.codeVerifier,
    codeChallengeMethod: "S256",
    state,
    verifiedAt: new Date().toISOString(),
    status: "pkce_verified",
  };

  window.sessionStorage.removeItem(DISCORD_PKCE_SESSION_KEY);
  saveDiscordAuth(handoff);

  return { ok: true, auth: handoff };
}
