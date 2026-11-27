"use client";

import { useState } from "react";
import { Flame, Monitor, Radio, Zap } from "lucide-react";
import type { AuraTheme } from "./KiFluidCanvas";

interface Props {
  powerLevel: number;
  theme: AuraTheme;
  onThemeChange: (next: AuraTheme) => void;
  scanlines: boolean;
  onToggleScanlines: () => void;
}

export function NostalgiaBar({
  powerLevel,
  theme,
  onThemeChange,
  scanlines,
  onToggleScanlines,
}: Props) {
  const [expanded, setExpanded] = useState(false);

  return (
    <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-emerald-400/35 bg-slate-950/85 px-4 py-2.5 text-xs backdrop-blur">
      <div className="flex items-center gap-3">
        <span className="inline-flex items-center gap-1.5 font-mono font-bold text-emerald-400">
          <Radio className="h-3.5 w-3.5 animate-pulse" />
          SCOUTER PL:
          <span className="text-sm text-amber-300">{powerLevel.toLocaleString()}</span>
        </span>
        <span className="hidden text-slate-400 sm:inline">
          Move cursor or click to charge Ki fluid vortices
        </span>
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        {(
          [
            ["ssj", "SSJ Gold", Flame],
            ["kamehameha", "Kamehameha", Zap],
            ["overdrive", "SSJ3", Flame],
          ] as const
        ).map(([key, label, Icon]) => (
          <button
            key={key}
            type="button"
            onClick={() => onThemeChange(key)}
            className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1 font-bold transition ${
              theme === key
                ? "bg-amber-400 text-slate-950"
                : "border border-slate-700 bg-slate-900 text-slate-300 hover:border-amber-400/50"
            }`}
          >
            <Icon className="h-3 w-3" />
            {label}
          </button>
        ))}

        <button
          type="button"
          onClick={onToggleScanlines}
          className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1 font-bold transition ${
            scanlines
              ? "bg-emerald-400 text-slate-950"
              : "border border-slate-700 bg-slate-900 text-slate-300 hover:border-emerald-400/50"
          }`}
        >
          <Monitor className="h-3 w-3" />
          GBA LCD
        </button>

        <button
          type="button"
          onClick={() => setExpanded((v) => !v)}
          className="hidden rounded-lg border border-slate-700 bg-slate-900 px-2 py-1 font-mono text-[10px] text-slate-400 hover:text-white md:inline-block"
        >
          {expanded ? "Hide Sagas" : "Sagas 1-9"}
        </button>
      </div>

      {expanded && (
        <div className="mt-1 flex w-full flex-wrap gap-1.5 border-t border-slate-800 pt-2 text-[11px] font-semibold text-slate-300">
          {[
            "1. Other World",
            "2. Great Saiyaman",
            "3. World Tournament",
            "4. Babidi",
            "5. Majin Buu",
            "6. Fusion",
            "7. Super Buu",
            "8. Janemba",
            "9. Kid Buu",
          ].map((saga) => (
            <span
              key={saga}
              className="rounded-md border border-slate-800 bg-slate-900/90 px-2 py-0.5 text-amber-200/90"
            >
              {saga}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}
