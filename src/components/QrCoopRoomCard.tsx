"use client";

import { useCallback, useEffect, useMemo, useState } from "react";
import QRCode from "qrcode";
import { Check, Copy, QrCode, Smartphone, Users, Download } from "lucide-react";

interface BeforeInstallPromptEvent extends Event {
  prompt: () => Promise<void>;
  userChoice: Promise<{ outcome: "accepted" | "dismissed" }>;
}

const ROOM_ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

function randomRoomCode(): string {
  const bytes = new Uint8Array(6);
  if (typeof crypto !== "undefined" && crypto.getRandomValues) {
    crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i++) bytes[i] = Math.floor(Math.random() * 256);
  }
  return Array.from(bytes, (b) => ROOM_ALPHABET[b % ROOM_ALPHABET.length]).join("");
}

function sanitizeRoomCode(raw: string): string {
  return raw
    .toUpperCase()
    .replace(/[^A-Z0-9]/g, "")
    .slice(0, 8);
}

export function QrCoopRoomCard({ romReady }: { romReady: boolean }) {
  const [roomCode, setRoomCode] = useState<string>("");
  const [joinInput, setJoinInput] = useState<string>("");
  const [joinedViaQr, setJoinedViaQr] = useState<boolean>(false);
  const [qrDataUrl, setQrDataUrl] = useState<string | null>(null);
  const [copied, setCopied] = useState<boolean>(false);
  const [installPrompt, setInstallPrompt] = useState<BeforeInstallPromptEvent | null>(null);
  const [isIos, setIsIos] = useState<boolean>(false);
  const [isStandalone, setIsStandalone] = useState<boolean>(false);

  // Read ?room=XXXX when a mobile player scans a QR code or clicks an invite link.
  useEffect(() => {
    if (typeof window === "undefined") return;
    const params = new URLSearchParams(window.location.search);
    const paramRoom = sanitizeRoomCode(params.get("room") ?? "");
    if (paramRoom.length >= 4) {
      setRoomCode(paramRoom);
      setJoinInput(paramRoom);
      setJoinedViaQr(true);
    }

    const ua = window.navigator.userAgent;
    setIsIos(/iPad|iPhone|iPod/.test(ua));
    setIsStandalone(
      window.matchMedia("(display-mode: standalone)").matches ||
        Boolean((window.navigator as Navigator & { standalone?: boolean }).standalone)
    );

    const onBeforeInstall = (e: Event) => {
      e.preventDefault();
      setInstallPrompt(e as BeforeInstallPromptEvent);
    };
    window.addEventListener("beforeinstallprompt", onBeforeInstall);
    return () => window.removeEventListener("beforeinstallprompt", onBeforeInstall);
  }, []);

  const inviteUrl = useMemo(() => {
    if (!roomCode) return "";
    const base =
      typeof window !== "undefined"
        ? `${window.location.origin}/logmmo/play/`
        : "https://4cecoder.github.io/logmmo/play/";
    return `${base}?room=${encodeURIComponent(roomCode)}`;
  }, [roomCode]);

  useEffect(() => {
    if (!inviteUrl) {
      setQrDataUrl(null);
      return;
    }
    let cancelled = false;
    QRCode.toDataURL(inviteUrl, {
      width: 220,
      margin: 2,
      color: { dark: "#0f172a", light: "#ffffff" },
    })
      .then((url) => {
        if (!cancelled) setQrDataUrl(url);
      })
      .catch(() => {
        if (!cancelled) setQrDataUrl(null);
      });
    return () => {
      cancelled = true;
    };
  }, [inviteUrl]);

  const handleHostRoom = useCallback(() => {
    const code = randomRoomCode();
    setRoomCode(code);
    setJoinInput(code);
    setJoinedViaQr(false);
    if (typeof window !== "undefined") {
      const url = new URL(window.location.href);
      url.searchParams.set("room", code);
      window.history.replaceState({}, "", url.toString());
    }
  }, []);

  const handleJoinRoom = useCallback(() => {
    const code = sanitizeRoomCode(joinInput);
    if (code.length < 4) return;
    setRoomCode(code);
    setJoinedViaQr(true);
    if (typeof window !== "undefined") {
      const url = new URL(window.location.href);
      url.searchParams.set("room", code);
      window.history.replaceState({}, "", url.toString());
    }
  }, [joinInput]);

  const handleCopyLink = useCallback(async () => {
    if (!inviteUrl) return;
    try {
      await navigator.clipboard.writeText(inviteUrl);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch {
      // Clipboard unavailable
    }
  }, [inviteUrl]);

  const handleInstallPwa = useCallback(async () => {
    if (!installPrompt) return;
    await installPrompt.prompt();
    setInstallPrompt(null);
  }, [installPrompt]);

  return (
    <section className="rounded-2xl border border-sky-400/30 bg-slate-900/75 p-5 shadow-lg shadow-sky-950/30">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="space-y-1">
          <div className="inline-flex items-center gap-2 text-xs font-bold uppercase tracking-wider text-sky-300">
            <QrCode className="h-4 w-4" /> Mobile QR-Code Co-Op Join &amp; Installable PWA
          </div>
          <h2 className="text-lg font-extrabold text-white">
            {joinedViaQr && roomCode
              ? `Joined Co-Op Room ${roomCode}`
              : "Scan QR on iOS or Android — No App Store Required"}
          </h2>
          <p className="max-w-xl text-xs text-slate-300">
            Host a room and let friends scan the QR code with their phone camera. Runs fullscreen as
            a Safari/Chrome PWA with touch &amp; Bluetooth gamepad support. Your BYOR ROM stays saved
            locally on-device in IndexedDB.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {installPrompt && !isStandalone && (
            <button
              type="button"
              onClick={handleInstallPwa}
              className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl bg-gradient-to-b from-sky-400 to-sky-600 px-3.5 py-2 text-xs font-extrabold text-slate-950 hover:brightness-110"
            >
              <Download className="h-4 w-4" /> Install PWA
            </button>
          )}
          <button
            type="button"
            onClick={handleHostRoom}
            className="inline-flex min-h-[40px] items-center gap-1.5 rounded-xl border border-amber-400/40 bg-amber-400/15 px-3.5 py-2 text-xs font-bold text-amber-200 hover:bg-amber-400/25"
          >
            <Users className="h-4 w-4" /> {roomCode ? "New Room Code" : "Host Co-Op Room"}
          </button>
        </div>
      </div>

      <div className="mt-4 grid gap-4 md:grid-cols-[1fr_auto]">
        <div className="space-y-3">
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="text"
              value={joinInput}
              onChange={(e) => setJoinInput(sanitizeRoomCode(e.target.value))}
              placeholder="ENTER ROOM CODE (E.G. KAME7X)"
              className="min-h-[42px] flex-1 rounded-xl border border-slate-700 bg-slate-950/80 px-3 font-mono text-sm font-bold tracking-widest text-white placeholder:text-slate-500 focus:border-sky-400 focus:outline-none"
            />
            <button
              type="button"
              onClick={handleJoinRoom}
              disabled={joinInput.length < 4}
              className="min-h-[42px] rounded-xl border border-sky-400/40 bg-sky-500/20 px-4 text-xs font-bold text-sky-200 hover:bg-sky-500/30 disabled:opacity-40"
            >
              Join Room
            </button>
          </div>

          {roomCode && (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-slate-800 bg-slate-950/70 px-3 py-2 text-xs">
              <div className="truncate font-mono text-slate-300">
                Room <span className="font-bold text-amber-300">{roomCode}</span>{" "}
                <span className="text-slate-500">|</span>{" "}
                <span className={romReady ? "text-emerald-300" : "text-amber-300"}>
                  {romReady
                    ? "ROM verified — ready to launch"
                    : "Drop dbz.gba below once to enter room"}
                </span>
              </div>
              <button
                type="button"
                onClick={handleCopyLink}
                className="inline-flex items-center gap-1 rounded-lg border border-slate-700 bg-slate-900 px-2.5 py-1 text-[11px] font-bold text-slate-200 hover:border-sky-400/50"
              >
                {copied ? (
                  <>
                    <Check className="h-3.5 w-3.5 text-emerald-400" /> Copied
                  </>
                ) : (
                  <>
                    <Copy className="h-3.5 w-3.5" /> Copy Invite Link
                  </>
                )}
              </button>
            </div>
          )}

          {isIos && !isStandalone && (
            <div className="flex items-center gap-2 rounded-xl border border-indigo-400/25 bg-indigo-950/30 px-3 py-2 text-xs text-indigo-200">
              <Smartphone className="h-4 w-4 shrink-0 text-indigo-300" />
              <span>
                <strong>iPhone / iPad Tip:</strong> Tap Safari&apos;s <strong>Share</strong> button
                and choose <strong>Add to Home Screen</strong> for fullscreen 60 FPS PWA mode.
              </span>
            </div>
          )}
        </div>

        {qrDataUrl && (
          <div className="flex flex-col items-center justify-center rounded-2xl border border-slate-700/80 bg-white p-3">
            {/* eslint-disable-next-line @next/next/no-img-element */}
            <img
              src={qrDataUrl}
              alt={`Scan to join LogMMO Co-Op Room ${roomCode}`}
              className="h-36 w-36 rounded-lg"
            />
            <span className="mt-1.5 font-mono text-[11px] font-black tracking-widest text-slate-900">
              ROOM {roomCode}
            </span>
          </div>
        )}
      </div>
    </section>
  );
}
