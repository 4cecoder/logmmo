import { ShieldCheck } from "lucide-react";

export default function TermsPage() {
  return (
    <main className="mx-auto max-w-4xl space-y-8 px-4 py-10 sm:px-5">
      <header className="space-y-2">
        <div className="inline-flex items-center gap-2 text-xs font-bold uppercase tracking-wider text-amber-400">
          <ShieldCheck className="h-4 w-4" /> Legal
        </div>
        <h1 className="text-3xl font-black text-white sm:text-4xl">LogMMO Terms of Service</h1>
        <p className="text-xs text-slate-400">Last updated: November 27, 2026</p>
      </header>

      <section className="space-y-4 rounded-2xl border border-slate-800 bg-slate-900/70 p-6 text-sm leading-relaxed text-slate-300">
        <h2 className="text-lg font-bold text-white">1. Bring Your Own ROM (BYOR) Policy</h2>
        <p>
          LogMMO is an independent, non-commercial fan engineering and preservation engine. LogMMO
          does not host, bundle, or distribute copyrighted game ROMs, sprites, maps, audio, or
          intellectual property. By using LogMMO, you confirm that you supply your own legally
          obtained cartridge dump.
        </p>

        <h2 className="text-lg font-bold text-white">2. Online Co-Op, MMO Hub &amp; Conduct</h2>
        <p>
          When participating in LogMMO online sessions, Discord integrations, or voice channels, you
          agree not to grief host story progression, exploit speed/memory cheats, harass other
          players, or distribute unauthorized copyrighted material. Room hosts and moderators may
          mute or kick players at any time.
        </p>

        <h2 className="text-lg font-bold text-white">3. Open-Source Software As-Is</h2>
        <p>
          LogMMO is provided &quot;as is&quot; without warranties of any kind. Source code and
          releases are published transparently at{" "}
          <a
            href="https://github.com/4cecoder/logmmo"
            className="text-amber-300 underline"
            target="_blank"
            rel="noreferrer"
          >
            github.com/4cecoder/logmmo
          </a>
          .
        </p>

        <h2 className="text-lg font-bold text-white">4. Trademarks</h2>
        <p>
          Dragon Ball Z, The Legacy of Goku, and Buu&apos;s Fury are trademarks of their respective
          owners (Bird Studio / Shueisha / Toei Animation / Bandai Namco Entertainment). LogMMO is
          not affiliated with or endorsed by any trademark holder.
        </p>
      </section>
    </main>
  );
}
