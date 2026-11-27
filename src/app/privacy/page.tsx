import { Lock } from "lucide-react";

export default function PrivacyPage() {
  return (
    <main className="mx-auto max-w-4xl space-y-8 px-4 py-10 sm:px-5">
      <header className="space-y-2">
        <div className="inline-flex items-center gap-2 text-xs font-bold uppercase tracking-wider text-amber-400">
          <Lock className="h-4 w-4" /> Legal
        </div>
        <h1 className="text-3xl font-black text-white sm:text-4xl">LogMMO Privacy Policy</h1>
        <p className="text-xs text-slate-400">Last updated: November 27, 2026</p>
      </header>

      <section className="space-y-4 rounded-2xl border border-slate-800 bg-slate-900/70 p-6 text-sm leading-relaxed text-slate-300">
        <h2 className="text-lg font-bold text-white">1. Zero ROM Uploads</h2>
        <p>
          Any GBA ROM file you load into the LogMMO desktop app, Android app, or browser WebAssembly
          page is verified and processed 100% locally on your own device. LogMMO never uploads your
          ROM or save files to external servers unless you explicitly enable cloud sync.
        </p>

        <h2 className="text-lg font-bold text-white">2. Discord OAuth2 &amp; Account Data</h2>
        <p>
          If you choose to sign in with Discord OAuth2, LogMMO requests only your basic public
          identity (Discord user ID, display name, and avatar) to display your profile in co-op
          rooms and the World Hub. We never request your email, direct messages, or server lists,
          and we never sell user data.
        </p>

        <h2 className="text-lg font-bold text-white">3. Bug Reports &amp; Auto-Updates</h2>
        <p>
          Auto-update checks read only the public static manifest from GitHub Releases
          (<code className="text-amber-300">latest.json</code>). Submitting an in-game F2 bug
          report sends only the screenshot and gameplay telemetry you explicitly approve.
        </p>

        <h2 className="text-lg font-bold text-white">4. Data Deletion</h2>
        <p>
          You may revoke Discord OAuth2 access at any time in Discord User Settings -&gt; Authorized
          Apps, or request deletion of any community profile data via{" "}
          <a
            href="https://github.com/4cecoder/logmmo/issues"
            className="text-amber-300 underline"
            target="_blank"
            rel="noreferrer"
          >
            GitHub Issues
          </a>
          .
        </p>
      </section>
    </main>
  );
}
