"use client";

import { useEffect, useState } from "react";
import { Download, ExternalLink, ShieldCheck } from "lucide-react";
import { DownloadGrid } from "@/components/DownloadGrid";

interface GhRelease {
  id: number;
  tag_name: string;
  name: string;
  published_at: string;
  html_url: string;
  assets: Array<{ name: string; size: number; browser_download_url: string }>;
}

export default function DownloadPage() {
  const [releases, setReleases] = useState<GhRelease[]>([]);

  useEffect(() => {
    fetch("https://api.github.com/repos/4cecoder/logmmo/releases?per_page=6")
      .then((r) => (r.ok ? r.json() : []))
      .then((data: GhRelease[]) => {
        if (Array.isArray(data)) setReleases(data);
      })
      .catch(() => {});
  }, []);

  return (
    <main className="mx-auto max-w-6xl space-y-12 px-5 py-10">
      <header className="space-y-2">
        <div className="inline-flex items-center gap-2 text-xs font-bold uppercase tracking-wider text-amber-400">
          <Download className="h-4 w-4" /> Official Cross-Platform Builds
        </div>
        <h1 className="text-3xl font-black text-white sm:text-4xl">LogMMO Download Center</h1>
        <p className="max-w-2xl text-sm text-slate-300">
          Every build is compiled cleanly via GitHub Actions, SHA-256 checksummed, and ships with
          automatic update notifications.
        </p>
      </header>

      <DownloadGrid />

      <section className="space-y-4">
        <div className="flex items-center gap-2">
          <ShieldCheck className="h-5 w-5 text-emerald-400" />
          <h2 className="text-xl font-bold text-white">Recent GitHub Releases</h2>
        </div>

        {releases.length === 0 ? (
          <div className="rounded-2xl border border-slate-800 bg-slate-900/60 p-6 text-sm text-slate-400">
            Loading live releases from{" "}
            <a
              href="https://github.com/4cecoder/logmmo/releases"
              className="text-amber-300 underline"
            >
              github.com/4cecoder/logmmo/releases
            </a>
            ...
          </div>
        ) : (
          <div className="space-y-4">
            {releases.map((rel) => (
              <div
                key={rel.id}
                className="rounded-2xl border border-slate-800 bg-slate-900/70 p-5 space-y-3"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <span className="text-lg font-extrabold text-white">
                      {rel.name || rel.tag_name}
                    </span>
                    <span className="ml-3 text-xs text-slate-400">
                      {new Date(rel.published_at).toLocaleDateString()}
                    </span>
                  </div>
                  <a
                    href={rel.html_url}
                    target="_blank"
                    rel="noreferrer"
                    className="inline-flex items-center gap-1.5 text-xs font-bold text-amber-300 hover:underline"
                  >
                    View on GitHub <ExternalLink className="h-3.5 w-3.5" />
                  </a>
                </div>
                <div className="flex flex-wrap gap-2">
                  {rel.assets.map((a) => (
                    <a
                      key={a.name}
                      href={a.browser_download_url}
                      className="rounded-lg border border-slate-700 bg-slate-950 px-3 py-1.5 text-xs font-mono text-slate-200 hover:border-amber-400/60 hover:text-amber-300"
                    >
                      {a.name} ({(a.size / (1024 * 1024)).toFixed(1)} MB)
                    </a>
                  ))}
                </div>
              </div>
            ))}
          </div>
        )}
      </section>
    </main>
  );
}
