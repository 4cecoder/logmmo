"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { useState } from "react";
import { Bug, Compass, Download, GitBranch, Home, Map, Terminal } from "lucide-react";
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
  const [byorOpen, setByorOpen] = useState(false);
  const [bugOpen, setBugOpen] = useState(false);

  return (
    <>
      <nav className="sticky top-0 z-40 border-b border-slate-800/80 bg-slate-950/80 backdrop-blur-md">
        <div className="mx-auto flex max-w-6xl items-center justify-between gap-3 px-4 py-3">
          <Link href="/" className="flex items-center gap-2.5">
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
              const active =
                item.href === "/"
                  ? pathname === "/" || pathname === "/logmmo" || pathname === "/logmmo/"
                  : pathname.includes(item.href.replace(/\/$/, ""));
              return (
                <Link
                  key={item.href}
                  href={item.href}
                  className={`flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-bold transition ${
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

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => setByorOpen(true)}
              className="hidden items-center gap-1.5 rounded-lg border border-slate-700 bg-slate-900 px-3 py-1.5 text-xs font-bold text-slate-200 hover:border-amber-400/50 sm:inline-flex"
            >
              <Terminal className="h-3.5 w-3.5 text-amber-400" />
              BYOR Setup
            </button>
            <button
              type="button"
              onClick={() => setBugOpen(true)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-rose-500/40 bg-rose-500/10 px-3 py-1.5 text-xs font-bold text-rose-300 hover:bg-rose-500/20"
            >
              <Bug className="h-3.5 w-3.5" />
              Report
            </button>
            <a
              href="https://github.com/4cecoder/logmmo"
              target="_blank"
              rel="noreferrer"
              className="inline-flex items-center justify-center rounded-lg border border-slate-700 bg-slate-900 p-1.5 text-slate-200 hover:border-amber-400/50 hover:text-amber-300"
              aria-label="GitHub Repository"
            >
              <GitBranch className="h-4 w-4" />
            </a>
          </div>
        </div>
      </nav>

      <ByorModal open={byorOpen} onClose={() => setByorOpen(false)} />
      <ReportBugModal open={bugOpen} onClose={() => setBugOpen(false)} />
    </>
  );
}
