import type { Metadata, Viewport } from "next";
import { Chakra_Petch, JetBrains_Mono, Space_Grotesk } from "next/font/google";
import Link from "next/link";
import { Navbar } from "@/components/Navbar";
import { PwaRegister } from "@/components/PwaRegister";
import "./globals.css";

const displayFont = Chakra_Petch({
  subsets: ["latin"],
  weight: ["600", "700"],
  variable: "--font-display",
  display: "swap",
});

const sansFont = Space_Grotesk({
  subsets: ["latin"],
  weight: ["400", "500", "600", "700"],
  variable: "--font-sans",
  display: "swap",
});

const monoFont = JetBrains_Mono({
  subsets: ["latin"],
  weight: ["400", "600", "700"],
  variable: "--font-mono",
  display: "swap",
});

export const viewport: Viewport = {
  themeColor: "#f59e0b",
};

export const metadata: Metadata = {
  metadataBase: new URL("https://4cecoder.github.io/logmmo/"),
  title: {
    default: "LogMMO | 16:9 HD 60 FPS Remaster & Online Co-Op Engine",
    template: "%s | LogMMO",
  },
  description:
    "Play Legacy of Goku / Buu's Fury natively at 60 FPS in 16:9 HD across macOS, Windows, Linux / Steam Deck, and Android with Co-Op, Retina HUD, and one-click auto-updates (BYOR).",
  manifest: "/logmmo/site.webmanifest",
  appleWebApp: {
    capable: true,
    title: "LogMMO",
    statusBarStyle: "black-translucent",
  },
  openGraph: {
    type: "website",
    siteName: "LogMMO",
    url: "https://4cecoder.github.io/logmmo/",
    title: "LogMMO: 16:9 HD 60 FPS Remaster & Online Engine",
    description:
      "Native Rust + Bevy crossplay client for macOS, Windows, Linux / Steam Deck, and Android with Co-Op, Retina HUD art, and GitHub Releases auto-updates.",
    images: [
      {
        url: "https://4cecoder.github.io/logmmo/social_preview_1280x640.png",
        width: 1280,
        height: 640,
        alt: "LogMMO 16:9 HD 60 FPS Cross-Platform Engine",
      },
    ],
  },
  twitter: {
    card: "summary_large_image",
    title: "LogMMO: 16:9 HD 60 FPS Remaster & Online Engine",
    description:
      "Play Legacy of Goku / Buu's Fury natively at 60 FPS on macOS, Windows, Linux / Steam Deck, and Android (BYOR).",
    images: ["https://4cecoder.github.io/logmmo/social_preview_1280x640.png"],
  },
  icons: {
    icon: [
      { url: "/logmmo/favicon.ico", sizes: "any" },
      { url: "/logmmo/icon_512.png", type: "image/png" },
    ],
    apple: "/logmmo/apple-touch-icon.png",
  },
};

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html
      lang="en"
      className={`${displayFont.variable} ${sansFont.variable} ${monoFont.variable}`}
    >
      <body className="font-sans antialiased selection:bg-amber-400 selection:text-slate-950">
        <PwaRegister />
        <Navbar />
        {children}
        <footer className="mt-16 border-t border-slate-800/80 bg-slate-950/60 py-8">
          <div className="mx-auto flex max-w-6xl flex-col items-center justify-between gap-4 px-5 text-xs text-slate-400 sm:flex-row">
            <p>
              LogMMO is an independent fan engineering project. Zero copyrighted ROM assets are
              hosted or distributed (BYOR).
            </p>
            <div className="flex flex-wrap gap-4 font-semibold text-slate-300">
              <Link href="/download/" className="hover:text-amber-300">
                Downloads
              </Link>
              <Link href="/setup/" className="hover:text-amber-300">
                BYOR Guide
              </Link>
              <Link href="/roadmap/" className="hover:text-amber-300">
                Roadmap
              </Link>
              <Link href="/report/" className="hover:text-amber-300">
                Bug Hub
              </Link>
              <a
                href="https://discord.gg/PYF7EezEge"
                target="_blank"
                rel="noreferrer"
                className="text-indigo-300 hover:text-indigo-200"
              >
                Discord
              </a>
              <a
                href="https://github.com/4cecoder/logmmo"
                target="_blank"
                rel="noreferrer"
                className="hover:text-amber-300"
              >
                GitHub
              </a>
            </div>
          </div>
        </footer>
      </body>
    </html>
  );
}
