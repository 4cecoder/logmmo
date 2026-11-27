export interface BugTelemetry {
  screen?: string;
  map?: number[];
  player_pixels?: number[];
  hp?: number[];
  ki?: number[];
  active_technique?: number;
  zenie?: number;
  player_pose?: number[];
  object_count?: number;
  enemy_count?: number;
  duplicate_spawns?: number;
  map_layers?: unknown[];
  [key: string]: unknown;
}

export interface BugRecord {
  id: string;
  signature: string;
  status: "open" | "fixed" | string;
  category: string;
  note: string;
  votes: number;
  reporters: string[];
  platforms: string[];
  telemetry: BugTelemetry;
  screenshot_path: string | null;
  save_path: string | null;
  priority_score: number;
  created_at: number;
  updated_at: number;
  fixed_at: number | null;
  resolution: string | null;
}

export const SEVERITY_WEIGHTS: Record<string, number> = {
  CRASH: 5,
  SOFTLOCK: 5,
  BUG: 3,
  VISUAL: 2,
  UX: 1,
};

const STOPWORDS = new Set([
  "a",
  "about",
  "above",
  "after",
  "all",
  "also",
  "am",
  "an",
  "and",
  "any",
  "are",
  "as",
  "at",
  "be",
  "been",
  "before",
  "being",
  "below",
  "between",
  "but",
  "by",
  "can",
  "cant",
  "cannot",
  "could",
  "did",
  "didnt",
  "do",
  "does",
  "doesnt",
  "doing",
  "dont",
  "for",
  "from",
  "get",
  "gets",
  "got",
  "had",
  "has",
  "have",
  "here",
  "how",
  "i",
  "if",
  "im",
  "in",
  "into",
  "is",
  "isnt",
  "it",
  "its",
  "just",
  "like",
  "me",
  "more",
  "my",
  "no",
  "not",
  "now",
  "of",
  "on",
  "only",
  "or",
  "our",
  "out",
  "really",
  "should",
  "so",
  "some",
  "sometimes",
  "still",
  "than",
  "that",
  "the",
  "their",
  "them",
  "then",
  "there",
  "these",
  "they",
  "this",
  "those",
  "to",
  "too",
  "up",
  "very",
  "was",
  "we",
  "were",
  "what",
  "when",
  "where",
  "which",
  "while",
  "who",
  "will",
  "with",
  "wont",
  "would",
  "you",
  "your",
]);

export function normalizeCategory(category?: string): string {
  const clean = (category ?? "BUG").trim().toUpperCase();
  return clean.length > 0 ? clean : "BUG";
}

export function severityWeight(category?: string): number {
  const norm = normalizeCategory(category);
  return SEVERITY_WEIGHTS[norm] ?? 3;
}

export function computePriorityScore(category: string, votes: number): number {
  const safeVotes = Math.max(1, Math.floor(votes));
  return severityWeight(category) * safeVotes;
}

export function extractTopKeywords(note: string, maxKeywords = 5): string[] {
  const cleaned = (note ?? "")
    .toLowerCase()
    .replace(/['’]/g, "")
    .replace(/[^a-z0-9]+/g, " ")
    .trim();

  if (!cleaned) return [];

  const counts = new Map<string, number>();
  for (const raw of cleaned.split(/\s+/)) {
    const token = raw.slice(0, 24);
    if (token.length < 3 || STOPWORDS.has(token)) continue;
    counts.set(token, (counts.get(token) ?? 0) + 1);
  }

  return Array.from(counts.entries())
    .sort((a, b) => {
      if (b[1] !== a[1]) return b[1] - a[1];
      return a[0].localeCompare(b[0]);
    })
    .slice(0, maxKeywords)
    .map(([word]) => word)
    .sort((a, b) => a.localeCompare(b));
}

export function formatMapKey(map?: number[]): string {
  if (!Array.isArray(map) || map.length === 0) return "0,0,0";
  return map.slice(0, 3).map((n) => (Number.isFinite(Number(n)) ? Math.trunc(Number(n)) : 0)).join(",");
}

export function computeSignature(input: {
  telemetry?: BugTelemetry;
  category?: string;
  note?: string;
}): string {
  const category = normalizeCategory(input.category);
  const screen = (input.telemetry?.screen ?? "unknown").toString().trim().toLowerCase() || "unknown";
  const mapKey = formatMapKey(input.telemetry?.map);
  const keywords = extractTopKeywords(input.note ?? "", 5);
  return `${category}|${screen}|${mapKey}|${keywords.join(",")}`;
}

export interface DiscordEmbedField {
  name: string;
  value: string;
  inline?: boolean;
}

export interface DiscordEmbed {
  title: string;
  description: string;
  color: number;
  url?: string;
  fields: DiscordEmbedField[];
  image?: { url: string };
  footer?: { text: string };
  timestamp: string;
}

export interface DiscordWebhookPayload {
  username: string;
  embeds: DiscordEmbed[];
}

function formatTelemetrySummary(t: BugTelemetry): { location: string; vitals: string } {
  const mapStr = formatMapKey(t.map);
  const screen = t.screen ?? "Unknown";
  const pos = Array.isArray(t.player_pixels) && t.player_pixels.length >= 2
    ? `(${t.player_pixels[0]}, ${t.player_pixels[1]})`
    : "n/a";
  const hp = Array.isArray(t.hp) && t.hp.length >= 2 ? `${t.hp[0]}/${t.hp[1]}` : "n/a";
  const ki = Array.isArray(t.ki) && t.ki.length >= 2 ? `${t.ki[0]}/${t.ki[1]}` : "n/a";
  const tech = t.active_technique !== undefined ? `${t.active_technique}` : "n/a";
  return {
    location: `Map (${mapStr}) / ${screen} @ ${pos}`,
    vitals: `HP ${hp} | Ki ${ki} | Tech ${tech}`,
  };
}

export function buildNewBugWebhookPayload(
  bug: BugRecord,
  hubPublicUrl?: string,
): DiscordWebhookPayload {
  const cat = normalizeCategory(bug.category);
  const isCritical = cat === "CRASH" || cat === "SOFTLOCK";
  const color = isCritical ? 0xef4444 : 0xf97316;
  const { location, vitals } = formatTelemetrySummary(bug.telemetry ?? {});

  const reporters = bug.reporters.length > 0 ? bug.reporters.join(", ") : "anonymous";
  const platforms = bug.platforms.length > 0 ? bug.platforms.join(", ") : "unknown";

  const embed: DiscordEmbed = {
    title: `[${bug.id}] ${cat} (Priority ${bug.priority_score})`,
    description: bug.note || "_No description provided._",
    color,
    fields: [
      { name: "Category", value: cat, inline: true },
      { name: "Priority", value: `P${bug.priority_score} (${bug.votes} vote${bug.votes === 1 ? "" : "s"})`, inline: true },
      { name: "Save Attached", value: bug.save_path ? "Yes (.eep)" : "No", inline: true },
      { name: "Location", value: location, inline: false },
      { name: "Vitals", value: vitals, inline: false },
      { name: "Reporter", value: reporters, inline: true },
      { name: "Platform", value: platforms, inline: true },
    ],
    footer: { text: "Buu's Fury Central Bug Hub" },
    timestamp: new Date(bug.created_at * 1000).toISOString(),
  };

  if (hubPublicUrl) {
    const base = hubPublicUrl.replace(/\/+$/, "");
    embed.url = base;
    if (bug.screenshot_path) {
      embed.image = { url: `${base}/data/${bug.screenshot_path}` };
    }
  }

  return {
    username: "Buu's Fury Bug Hub",
    embeds: [embed],
  };
}

export function buildResolvedBugWebhookPayload(
  bug: BugRecord,
  fixer?: string,
  hubPublicUrl?: string,
): DiscordWebhookPayload {
  const cat = normalizeCategory(bug.category);
  const mapStr = formatMapKey(bug.telemetry?.map);
  const reporters = bug.reporters.length > 0 ? bug.reporters.join(", ") : "anonymous";
  const resolution = bug.resolution || "Fixed";

  const embed: DiscordEmbed = {
    title: `[${bug.id}] RESOLVED (${cat})`,
    description: `**Resolution:** ${resolution}\n\n**Original report:** ${bug.note || "_No note_"}`,
    color: 0x22c55e,
    fields: [
      { name: "Fixed By", value: fixer?.trim() || "Dev Team", inline: true },
      { name: "Votes Resolved", value: String(bug.votes), inline: true },
      { name: "Map", value: `(${mapStr})`, inline: true },
      { name: "Reported By", value: reporters, inline: false },
    ],
    footer: { text: "Buu's Fury Central Bug Hub" },
    timestamp: new Date((bug.fixed_at ?? bug.updated_at) * 1000).toISOString(),
  };

  if (hubPublicUrl) {
    embed.url = hubPublicUrl.replace(/\/+$/, "");
  }

  return {
    username: "Buu's Fury Bug Hub",
    embeds: [embed],
  };
}
