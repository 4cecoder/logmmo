"use client";

import Link from "next/link";
import { usePathname, useRouter } from "next/navigation";
import { useEffect, useState } from "react";
import {
  Bug,
  Compass,
  Download,
  Gamepad2,
  GitBranch,
  Home,
  Map,
  Menu,
  Terminal,
  Trophy,
  Users,
  X,
} from "lucide-react";
import {
  DISCORD_AUTH_CHANGE_EVENT,
  getDiscordAuth,
  startDiscordLogin,
} from "@/lib/discordAuth";
import { ByorModal, ReportBugModal } from "./Modals";

function DiscordGlyph({ className = "h-3.5 w-3.5" }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      aria-hidden="true"
      className={className}
    >
      <path d="M20.317 4.37a19.791 19.791 0 0 0-4.885-1.515.074.074 0 0 0-.079.037c-.21.375-.444.864-.608 1.25a18.27 18.27 0 0 0-5.487 0 12.64 12.64 0 0 0-.617-1.25.077.077 0 0 0-.079-.037A19.736 19.736 0 0 0 3.677 4.37a.07.07 0 0 0-.032.027C.533 9.046-.32 13.58.099 18.057a.082.082 0 0 0 .031.057 19.9 19.9 0 0 0 5.993 3.03.078.078 0 0 0 .084-.028c.462-.63.874-1.295 1.226-1.994.021-.041.001-.09-.041-.106a13.107 13.107 0 0 1-1.872-.892.077.077 0 0 1-.008-.128 10.2 10.2 0 0 0 .372-.292.074.074 0 0 1 .077-.01c3.928 1.793 8.18 1.793 12.062 0a.074.074 0 0 1 .078.01c.12.098.246.198.373.292a.077.077 0 0 1-.006.127 12.299 12.299 0 0 1-1.873.892.077.077 0 0 0-.041.107c.36.698.772 1.362 1.225 1.993a.076.076 0 0 0 .084.028 19.839 19.839 0 0 0 6.002-3.03.077.077 0 0 0 .032-.054c.5-5.177-.838-9.674-3.549-13.66a.061.061 0 0 0-.031-.028ZM8.02 15.33c-1.183 0-2.157-1.085-2.157-2.419 0-1.333.956-2.419 2.157-2.419 1.21 0 2.176 1.096 2.157 2.42 0 1.333-.956 2.418-2.157 2.418Zm7.975 0c-1.183 0-2.157-1.085-2.157-2.419 0-1.333.955-2.419 2.157-2.419 1.21 0 2.176 1.096 2.157 2.42 0 1.333-.946 2.418-2.157 2.418Z" />
    </svg>
  );
}

const NAV_ITEMS = [
  { href: "/", label: "Home", icon: Home },
  { href: "/coop/", label: "Co-Op", icon: Users },
  { href: "/profile/", label: "Profile", icon: Trophy },
  { href: "/play/", label: "Play", icon: Gamepad2 },
  { href: "/download/", label: "Download", icon: Download },
  { href: "/setup/", label: "BYOR", icon: Compass },
  { href: "/roadmap/", label: "Roadmap", icon: Map },
  { href: "/report/", label: "Report", icon: Bug },
];

export function Navbar() {
  const pathname = usePathname() || "/";
  const router = useRouter();
  const [menuOpen, setMenuOpen] = useState(false);
  const [byorOpen, setByorOpen] = useState(false);
  const [bugOpen, setBugOpen] = useState(false);
  const [discordLinked, setDiscordLinked] = useState(false);
  const [authBusy, setAuthBusy] = useState(false);

  useEffect(() => {
    const syncAuth = () => setDiscordLinked(Boolean(getDiscordAuth()));
    syncAuth();
    window.addEventListener(DISCORD_AUTH_CHANGE_EVENT, syncAuth);
    window.addEventListener("storage", syncAuth);
    return () => {
      window.removeEventListener(DISCORD_AUTH_CHANGE_EVENT, syncAuth);
      window.removeEventListener("storage", syncAuth);
    };
  }, []);

  const handleDiscordClick = async () => {
    setMenuOpen(false);
    if (discordLinked) {
      router.push("/profile/");
      return;
    }
    setAuthBusy(true);
    try {
      await startDiscordLogin(pathname);
    } catch {
      setAuthBusy(false);
    }
  };

  const isActive = (href: string) =>
    href === "/"
      ? pathname === "/" || pathname === "/logmmo" || pathname === "/logmmo/"
      : pathname.includes(href.replace(/\/$/, ""));

  return (
    <>
      <nav className="sticky top-0 z-40 border-b border-slate-800/80 bg-slate-950/90 backdrop-blur-md">
        <div className="mx-auto flex max-w-6xl items-center justify-between gap-2.5 px-4 py-2.5 2xl:max-w-7xl">
          <Link href="/" className="flex shrink-0 items-center gap-2.5 whitespace-nowrap">
            <img
              src="/logmmo/icon_512.png"
              alt="LogMMO"
              className="h-9 w-9 shrink-0 rounded-lg border border-amber-400/40"
            />
            <span className="text-lg font-black tracking-tight text-white">
              Log<span className="text-amber-400">MMO</span>
            </span>
          </Link>

          {/* Desktop nav links only at lg (>=1024px) so 768-1023px never crowds or wraps */}
          <div className="hidden items-center gap-1 lg:flex">
            {NAV_ITEMS.map((item) => {
              const Icon = item.icon;
              const active = isActive(item.href);
              return (
                <Link
                  key={item.href}
                  href={item.href}
                  className={`inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-lg px-2.5 py-2 text-xs font-bold transition xl:px-3 ${
                    active
                      ? "bg-amber-400/15 text-amber-300 ring-1 ring-amber-400/40"
                      : "text-slate-300 hover:bg-slate-800/70 hover:text-white"
                  }`}
                >
                  <Icon className="h-3.5 w-3.5 shrink-0" />
                  {item.label}
                </Link>
              );
            })}
          </div>

          <div className="flex shrink-0 items-center gap-1.5 sm:gap-2">
            <button
              type="button"
              onClick={handleDiscordClick}
              disabled={authBusy}
              className={`hidden min-h-[36px] shrink-0 items-center gap-1.5 whitespace-nowrap rounded-lg border px-2.5 py-1.5 text-xs font-bold transition disabled:opacity-60 sm:inline-flex ${
                discordLinked
                  ? "border-cyan-400/50 bg-cyan-400/10 text-cyan-200 hover:border-amber-400/60 hover:text-amber-200"
                  : "border-indigo-400/40 bg-indigo-500/15 text-indigo-200 hover:border-indigo-300/70 hover:bg-indigo-500/25 hover:text-white"
              }`}
              title={discordLinked ? "Discord Linked (View Status)" : "Sign in with Discord (PKCE)"}
            >
              <DiscordGlyph className="h-3.5 w-3.5 shrink-0" />
              <span>{discordLinked ? "Discord" : authBusy ? "..." : "Discord"}</span>
              {discordLinked && (
                <span className="h-1.5 w-1.5 rounded-full bg-cyan-300" aria-hidden="true" />
              )}
            </button>
            <button
              type="button"
              onClick={() => setByorOpen(true)}
              className="hidden min-h-[36px] shrink-0 items-center gap-1.5 whitespace-nowrap rounded-lg border border-slate-700 bg-slate-900 px-2.5 py-1.5 text-xs font-bold text-slate-200 hover:border-amber-400/50 sm:inline-flex"
            >
              <Terminal className="h-3.5 w-3.5 shrink-0 text-amber-400" />
              BYOR
            </button>
            <a
              href="https://github.com/4cecoder/logmmo"
              target="_blank"
              rel="noreferrer"
              className="inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-slate-700 bg-slate-900 text-slate-200 hover:border-amber-400/50 hover:text-amber-300"
              aria-label="GitHub Repository"
            >
              <GitBranch className="h-4 w-4" />
            </a>
            <button
              type="button"
              onClick={() => setMenuOpen((v) => !v)}
              className="inline-flex h-10 w-10 shrink-0 items-center justify-center rounded-lg border border-slate-700 bg-slate-900 text-slate-200 hover:border-amber-400/50 lg:hidden"
              aria-label="Toggle navigation menu"
              aria-expanded={menuOpen}
            >
              {menuOpen ? <X className="h-5 w-5" /> : <Menu className="h-5 w-5" />}
            </button>
          </div>
        </div>

        {/* Tablet & Mobile Slide-Down Drawer (< 1024px) */}
        {menuOpen && (
          <div className="border-t border-slate-800/80 bg-slate-950/95 px-4 pb-4 pt-2 lg:hidden">
            <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
              {NAV_ITEMS.map((item) => {
                const Icon = item.icon;
                const active = isActive(item.href);
                return (
                  <Link
                    key={item.href}
                    href={item.href}
                    onClick={() => setMenuOpen(false)}
                    className={`flex min-h-[44px] items-center gap-3 whitespace-nowrap rounded-xl px-3.5 py-2.5 text-sm font-bold transition ${
                      active
                        ? "bg-amber-400/15 text-amber-300 ring-1 ring-amber-400/40"
                        : "text-slate-200 hover:bg-slate-800/80"
                    }`}
                  >
                    <Icon className="h-4 w-4 shrink-0" />
                    {item.label}
                  </Link>
                );
              })}
            </div>
            <div className="mt-3 grid grid-cols-1 gap-2 border-t border-slate-800 pt-3 sm:grid-cols-3">
              <button
                type="button"
                onClick={handleDiscordClick}
                disabled={authBusy}
                className={`inline-flex min-h-[44px] items-center justify-center gap-2 whitespace-nowrap rounded-xl border px-3 text-xs font-bold transition disabled:opacity-60 ${
                  discordLinked
                    ? "border-cyan-400/50 bg-cyan-400/10 text-cyan-200"
                    : "border-indigo-400/40 bg-indigo-500/15 text-indigo-100"
                }`}
              >
                <DiscordGlyph className="h-4 w-4 shrink-0" />
                {discordLinked ? "Discord Linked" : authBusy ? "Redirecting..." : "Sign in with Discord"}
              </button>
              <button
                type="button"
                onClick={() => {
                  setMenuOpen(false);
                  setByorOpen(true);
                }}
                className="inline-flex min-h-[44px] items-center justify-center gap-2 whitespace-nowrap rounded-xl border border-slate-700 bg-slate-900 px-3 text-xs font-bold text-slate-100"
              >
                <Terminal className="h-4 w-4 text-amber-400" />
                BYOR Wizard
              </button>
              <button
                type="button"
                onClick={() => {
                  setMenuOpen(false);
                  setBugOpen(true);
                }}
                className="inline-flex min-h-[44px] items-center justify-center gap-2 whitespace-nowrap rounded-xl border border-rose-500/40 bg-rose-500/15 px-3 text-xs font-bold text-rose-200"
              >
                <Bug className="h-4 w-4" />
                Report Issue
              </button>
            </div>
          </div>
        )}
      </nav>

      <ByorModal open={byorOpen} onClose={() => setByorOpen(false)} />
      <ReportBugModal open={bugOpen} onClose={() => setBugOpen(false)} />
    </>
  );
}
