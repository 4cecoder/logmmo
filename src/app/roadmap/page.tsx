import { CheckCircle2, Clock, Map, Rocket } from "lucide-react";

const MILESTONES = [
  {
    version: "v0.1.0-alpha.1",
    status: "shipped",
    title: "Cross-Platform BYOR Foundation",
    items: [
      "Pure-Rust 16:9 HD 60 FPS Bevy engine & 1:1 ROM bytecode VM",
      "All 23 playable techniques (Super Saiyan, SSJ3, Great Saiyaman, Fusion Dance)",
      "Automated GitHub Actions CI/CD for macOS, Windows, and Android",
      "In-app SHA-256 verified GitHub Releases auto-updater + F2 Bug Reporter",
    ],
  },
  {
    version: "v0.1.0-alpha.2",
    status: "active",
    title: "Linux / Steam Deck, Retina HUD & Android Auto-Updater",
    items: [
      "Linux x86_64 portable release + Steam Deck support",
      "Release-signed Android APK with 1-tap FileProvider auto-updater & versioned OBB",
      "Retina Nano Banana HUD & Scouter overlay + pure-Rust zero-Bevy buus-engine",
      "159-case E2E parity verification + egui Dev Studio with headless libmgba oracle",
    ],
  },
  {
    version: "v0.2.0-alpha.1",
    status: "planned",
    title: "LogMMO Online World Hub & Spatial Voice",
    items: [
      "Discord & GitHub OAuth2 PKCE accounts with cloud profile sync",
      "100s-of-players sharded World Hub + Host-Authoritative Anti-Grief Co-Op Story",
      "LiveKit spatial proximity voice chat (distance falloff, auto-EQ, RNNoise, muting)",
      "Server-authoritative anti-cheat & embedded in-launcher BYOR ROM carver",
    ],
  },
];

export default function RoadmapPage() {
  return (
    <main className="mx-auto max-w-5xl space-y-10 px-5 py-10">
      <header className="space-y-2">
        <div className="inline-flex items-center gap-2 text-xs font-bold uppercase tracking-wider text-amber-400">
          <Map className="h-4 w-4" /> Public Engineering Roadmap
        </div>
        <h1 className="text-3xl font-black text-white sm:text-4xl">From HD Remaster to LogMMO</h1>
        <p className="text-sm text-slate-300">
          Ship fast, verify every subsystem against real hardware behavior, and auto-update players
          every milestone.
        </p>
      </header>

      <div className="space-y-6">
        {MILESTONES.map((m) => (
          <section
            key={m.version}
            className="rounded-2xl border border-slate-800 bg-slate-900/70 p-6 space-y-3"
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2.5">
                {m.status === "shipped" ? (
                  <CheckCircle2 className="h-5 w-5 text-emerald-400" />
                ) : m.status === "active" ? (
                  <Rocket className="h-5 w-5 text-amber-400" />
                ) : (
                  <Clock className="h-5 w-5 text-sky-400" />
                )}
                <h2 className="text-xl font-extrabold text-white">
                  {m.version}: {m.title}
                </h2>
              </div>
              <span
                className={`rounded-full px-3 py-1 text-xs font-bold uppercase ${
                  m.status === "shipped"
                    ? "bg-emerald-500/15 text-emerald-300"
                    : m.status === "active"
                      ? "bg-amber-400/15 text-amber-300"
                      : "bg-sky-500/15 text-sky-300"
                }`}
              >
                {m.status}
              </span>
            </div>
            <ul className="space-y-1.5 pl-7 text-sm text-slate-300 list-disc">
              {m.items.map((item) => (
                <li key={item}>{item}</li>
              ))}
            </ul>
          </section>
        ))}
      </div>
    </main>
  );
}
