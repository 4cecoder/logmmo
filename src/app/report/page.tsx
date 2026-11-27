"use client";

import { useEffect, useState } from "react";
import { Bug, ExternalLink, PlusCircle } from "lucide-react";
import { ReportBugModal } from "@/components/Modals";

interface GhIssue {
  id: number;
  number: number;
  title: string;
  state: string;
  html_url: string;
  created_at: string;
  labels: Array<{ name: string }>;
}

export default function ReportPage() {
  const [issues, setIssues] = useState<GhIssue[]>([]);
  const [modalOpen, setModalOpen] = useState(false);

  useEffect(() => {
    fetch("https://api.github.com/repos/4cecoder/logmmo/issues?state=open&per_page=15")
      .then((r) => (r.ok ? r.json() : []))
      .then((data: GhIssue[]) => {
        if (Array.isArray(data)) setIssues(data);
      })
      .catch(() => {});
  }, []);

  return (
    <main className="mx-auto max-w-5xl space-y-8 px-5 py-10">
      <header className="flex flex-wrap items-end justify-between gap-4">
        <div className="space-y-2">
          <div className="inline-flex items-center gap-2 text-xs font-bold uppercase tracking-wider text-rose-400">
            <Bug className="h-4 w-4" /> GitHub Bug &amp; Feature Hub
          </div>
          <h1 className="text-3xl font-black text-white sm:text-4xl">Report Bugs &amp; Track Fixes</h1>
          <p className="text-sm text-slate-300">
            Press <kbd className="rounded bg-slate-800 px-1.5 py-0.5 text-xs text-amber-300">F2</kbd>{" "}
            in-game or submit directly to our GitHub issue tracker below.
          </p>
        </div>

        <button
          type="button"
          onClick={() => setModalOpen(true)}
          className="inline-flex items-center gap-2 rounded-xl bg-gradient-to-b from-amber-400 to-amber-600 px-4 py-2.5 text-sm font-extrabold text-slate-950 hover:brightness-110"
        >
          <PlusCircle className="h-4 w-4" /> New Bug / Feature Report
        </button>
      </header>

      <section className="space-y-3">
        <h2 className="text-lg font-bold text-white">Live Open Issues on GitHub</h2>
        {issues.length === 0 ? (
          <div className="rounded-2xl border border-slate-800 bg-slate-900/60 p-6 text-sm text-slate-400">
            Zero open issues right now! If you spot anything, click{" "}
            <button
              type="button"
              onClick={() => setModalOpen(true)}
              className="font-bold text-amber-300 underline"
            >
              New Bug / Feature Report
            </button>
            .
          </div>
        ) : (
          <div className="space-y-2.5">
            {issues.map((issue) => (
              <a
                key={issue.id}
                href={issue.html_url}
                target="_blank"
                rel="noreferrer"
                className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-slate-800 bg-slate-900/70 p-4 transition hover:border-amber-400/50"
              >
                <div className="space-y-1">
                  <div className="font-bold text-white">
                    <span className="mr-2 font-mono text-xs text-slate-400">#{issue.number}</span>
                    {issue.title}
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {issue.labels.map((l) => (
                      <span
                        key={l.name}
                        className="rounded-full bg-slate-800 px-2 py-0.5 text-[11px] font-semibold text-amber-300"
                      >
                        {l.name}
                      </span>
                    ))}
                  </div>
                </div>
                <ExternalLink className="h-4 w-4 text-slate-400" />
              </a>
            ))}
          </div>
        )}
      </section>

      <ReportBugModal open={modalOpen} onClose={() => setModalOpen(false)} />
    </main>
  );
}
