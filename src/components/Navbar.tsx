"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { useState } from "react";
import { Bug, Compass, Download, GitBranch, Home, Map, Menu, Terminal, X } from "lucide-react";
import { ByorModal, ReportBugModal } from "./Modals";

const NAV_ITEMS = [
  { href: "/", label: "Home", icon: Home },
  { href: "/download/", label: "Download", icon: Download },
  { href: "/setup/", label: "BYOR & Co-Op", icon: Compass },
  { href: "/roadmap/", label: "Roadmap", icon: Map },
  { href: "/report/", label: "Report", icon: Bug },
];

export function Navbar() {
  const pathname = usePathname() || "/";
  const [menuOpen, setMenuOpen] = useState(false);
  const [byorOpen, setByorOpen] = useState(false);
  const [bugOpen, setBugOpen] = useState(false);

  const isActive = (href: string) =>
    href === "/"
      ? pathname === "/" || pathname === "/logmmo" || pathname === "/logmmo/"
      : pathname.includes(href.replace(/\/$/, ""));

  return (
    <>
      <nav className="sticky top-0 z-40 border-b border-slate-800/80 bg-slate-950/85 backdrop-blur-md">
        <div className="mx-auto flex max-w-6xl items-center justify-between gap-2 px-4 py-2.5 2xl:max-w-7xl">
          <Link href="/" className="flex shrink-0 items-center gap-2.5">
            <img
              src="/logmmo/icon_512.png"
              alt="LogMMO"
              className="h-9 w-9 rounded-lg border border-amber-400/40"
            />
            <span className="text-lg font-black tracking-tight text-white">
              Log<span className="text-amber-400">MMO</span>
            </span>
          </Link>

          <div className="hidden items-center gap-1 md:flex">
            {NAV_ITEMS.map((item) => {
              const Icon = item.icon;
              const active = isActive(item.href);
              return (
                <Link
                  key={item.href}
                  href={item.href}
                  className={`flex items-center gap-1.5 rounded-lg px-3 py-2 text-xs font-bold transition ${
                    active
                      ? "bg-amber-400/15 text-amber-300 ring-1 ring-amber-400/40"
                      : "text-slate-300 hover:bg-slate-800/70 hover:text-white"
                  }`}
                >
                  <Icon className="h-3.5 w-3.5" />
                  {item.label}
                </Link>
              );
            })}
          </div>

          <div className="flex items-center gap-1.5 sm:gap-2">
            <button
              type="button"
              onClick={() => setByorOpen(true)}
              className="hidden min-h-[36px] items-center gap-1.5 rounded-lg border border-slate-700 bg-slate-900 px-3 py-1.5 text-xs font-bold text-slate-200 hover:border-amber-400/50 sm:inline-flex"
            >
              <Terminal className="h-3.5 w-3.5 text-amber-400" />
              BYOR
            </button>
            <button
              type="button"
              onClick={() => setBugOpen(true)}
              className="inline-flex min-h-[36px] items-center gap-1.5 rounded-lg border border-rose-500/40 bg-rose-500/10 px-2.5 py-1.5 text-xs font-bold text-rose-300 hover:bg-rose-500/20 sm:px-3"
            >
              <Bug className="h-3.5 w-3.5" />
              <span className="hidden xs:inline sm:inline">Report</span>
            </button>
            <a
              href="https://github.com/4cecoder/logmmo"
              target="_blank"
              rel="noreferrer"
              className="inline-flex h-9 w-9 items-center justify-center rounded-lg border border-slate-700 bg-slate-900 text-slate-200 hover:border-amber-400/50 hover:text-amber-300"
              aria-label="GitHub Repository"
            >
              <GitBranch className="h-4 w-4" />
            </a>
            <button
              type="button"
              onClick={() => setMenuOpen((v) => !v)}
              className="inline-flex h-10 w-10 items-center justify-center rounded-lg border border-slate-700 bg-slate-900 text-slate-200 hover:border-amber-400/50 md:hidden"
              aria-label="Toggle navigation menu"
              aria-expanded={menuOpen}
            >
              {menuOpen ? <X className="h-5 w-5" /> : <Menu className="h-5 w-5" />}
            </button>
          </div>
        </div>

        {/* Mobile Slide-Down Drawer */}
        {menuOpen && (
          <div className="border-t border-slate-800/80 bg-slate-950/95 px-4 pb-4 pt-2 md:hidden">
            <div className="grid grid-cols-1 gap-1.5">
              {NAV_ITEMS.map((item) => {
                const Icon = item.icon;
                const active = isActive(item.href);
                return (
                  <Link
                    key={item.href}
                    href={item.href}
                    onClick={() => setMenuOpen(false)}
                    className={`flex min-h-[44px] items-center gap-3 rounded-xl px-3.5 py-2.5 text-sm font-bold transition ${
                      active
                        ? "bg-amber-400/15 text-amber-300 ring-1 ring-amber-400/40"
                        : "text-slate-200 hover:bg-slate-800/80"
                    }`}
                  >
                    <Icon className="h-4 w-4" />
                    {item.label}
                  </Link>
                );
              })}
              <div className="mt-2 grid grid-cols-2 gap-2 border-t border-slate-800 pt-3">
                <button
                  type="button"
                  onClick={() => {
                    setMenuOpen(false);
                    setByorOpen(true);
                  }}
                  className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-slate-700 bg-slate-900 px-3 text-xs font-bold text-slate-100"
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
                  className="inline-flex min-h-[44px] items-center justify-center gap-2 rounded-xl border border-rose-500/40 bg-rose-500/15 px-3 text-xs font-bold text-rose-200"
                >
                  <Bug className="h-4 w-4" />
                  Report Issue
                </button>
              </div>
            </div>
          </div>
        )}
      </nav>

      <ByorModal open={byorOpen} onClose={() => setByorOpen(false)} />
      <ReportBugModal open={bugOpen} onClose={() => setBugOpen(false)} />
    </>
  );
}
