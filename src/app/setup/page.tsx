import { Compass, Gamepad2, Terminal, Users } from "lucide-react";

const CONTROLS = [
  ["Move", "Arrow Keys / WASD", "D-Pad / Left Stick"],
  ["Attack / Confirm (A)", "Z / J / Enter", "A (South)"],
  ["Energy / Cancel (B)", "X / K / Backspace", "B (East)"],
  ["Cycle Technique (L / R)", "Q / E", "LB / RB"],
  ["Transform / Scouter", "Tab / C", "Select"],
  ["Pause / Status Menu", "Escape / Enter", "Start"],
  ["Fullscreen / Aspect", "F11 / F9", "-"],
  ["Bug Reporter / Queue", "F2 / F3", "-"],
  ["Open Auto-Update", "F10", "-"],
];

export default function SetupPage() {
  return (
    <main className="mx-auto max-w-5xl space-y-10 px-5 py-10">
      <header className="space-y-2">
        <div className="inline-flex items-center gap-2 text-xs font-bold uppercase tracking-wider text-amber-400">
          <Compass className="h-4 w-4" /> Player Setup Guide
        </div>
        <h1 className="text-3xl font-black text-white sm:text-4xl">BYOR &amp; Online Co-Op Setup</h1>
        <p className="text-sm text-slate-300">
          Extract your legally dumped US GBA ROM once, launch in 16:9 HD, and invite friends to
          co-op.
        </p>
      </header>

      <section className="rounded-2xl border border-slate-800 bg-slate-900/70 p-6 space-y-3">
        <div className="flex items-center gap-2 text-amber-300">
          <Terminal className="h-5 w-5" />
          <h2 className="text-lg font-bold text-white">1. Bring Your Own ROM (BYOR)</h2>
        </div>
        <p className="text-sm text-slate-300">
          Verify your US GBA cartridge dump matches SHA-1{" "}
          <code className="rounded bg-slate-800 px-1.5 py-0.5 text-xs text-amber-300">
            f1c4b07554d2a3b1ad2f325307051e775ce68087
          </code>{" "}
          and extract locally:
        </p>
        <pre className="overflow-x-auto rounded-xl border border-slate-800 bg-black/70 p-4 text-xs text-emerald-300">
{`cargo run --release -p buus-tools -- extract /path/to/dbz.gba ./assets
./logmmo --assets ./assets`}
        </pre>
      </section>

      <section className="rounded-2xl border border-slate-800 bg-slate-900/70 p-6 space-y-3">
        <div className="flex items-center gap-2 text-amber-300">
          <Users className="h-5 w-5" />
          <h2 className="text-lg font-bold text-white">2. Host or Join Cross-Platform Co-Op</h2>
        </div>
        <pre className="overflow-x-auto rounded-xl border border-slate-800 bg-black/70 p-4 text-xs text-cyan-300">
{`# Host a co-op session
./logmmo --assets ./assets --host 0.0.0.0:7777 --name Goku

# Join from macOS, Windows, Linux, or Steam Deck
./logmmo --assets ./assets --join <HOST_IP>:7777 --name Vegeta`}
        </pre>
      </section>

      <section className="rounded-2xl border border-slate-800 bg-slate-900/70 p-6 space-y-4">
        <div className="flex items-center gap-2 text-amber-300">
          <Gamepad2 className="h-5 w-5" />
          <h2 className="text-lg font-bold text-white">3. Controls Reference</h2>
        </div>
        <div className="overflow-x-auto">
          <table className="w-full text-left text-sm">
            <thead>
              <tr className="border-b border-slate-800 text-xs uppercase text-slate-400">
                <th className="py-2 pr-4">Action</th>
                <th className="py-2 pr-4">Keyboard</th>
                <th className="py-2">Gamepad</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-800/70 text-slate-200">
              {CONTROLS.map(([act, kb, pad]) => (
                <tr key={act}>
                  <td className="py-2.5 pr-4 font-semibold text-white">{act}</td>
                  <td className="py-2.5 pr-4 font-mono text-xs text-amber-300">{kb}</td>
                  <td className="py-2.5 text-xs text-slate-300">{pad}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>
    </main>
  );
}
