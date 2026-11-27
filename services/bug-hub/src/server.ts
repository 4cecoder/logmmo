import { Database } from "bun:sqlite";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import {
  type BugRecord,
  type BugTelemetry,
  buildNewBugWebhookPayload,
  buildResolvedBugWebhookPayload,
  computePriorityScore,
  computeSignature,
  normalizeCategory,
} from "./triage";

export interface BugHubOptions {
  dbPath?: string;
  dataDir?: string;
  port?: number;
  hostname?: string;
  hubPublicUrl?: string;
  bugsWebhookUrl?: string;
  changelogWebhookUrl?: string;
  fetchFn?: typeof fetch;
}

interface RawBugRow {
  id: string;
  signature: string;
  status: string;
  category: string;
  note: string;
  votes: number;
  reporters_json: string;
  platforms_json: string;
  telemetry_json: string;
  screenshot_path: string | null;
  save_path: string | null;
  priority_score: number;
  created_at: number;
  updated_at: number;
  fixed_at: number | null;
  resolution: string | null;
}

function safeJsonParse<T>(raw: string | null | undefined, fallback: T): T {
  if (!raw) return fallback;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

function rowToRecord(row: RawBugRow): BugRecord {
  return {
    id: row.id,
    signature: row.signature,
    status: row.status,
    category: row.category,
    note: row.note,
    votes: row.votes,
    reporters: safeJsonParse<string[]>(row.reporters_json, []),
    platforms: safeJsonParse<string[]>(row.platforms_json, []),
    telemetry: safeJsonParse<BugTelemetry>(row.telemetry_json, {}),
    screenshot_path: row.screenshot_path,
    save_path: row.save_path,
    priority_score: row.priority_score,
    created_at: row.created_at,
    updated_at: row.updated_at,
    fixed_at: row.fixed_at,
    resolution: row.resolution,
  };
}

function stripDataUri(b64: string): string {
  const idx = b64.indexOf("base64,");
  return idx >= 0 ? b64.slice(idx + 7) : b64;
}

function nextBugId(db: Database): string {
  const rows = db.query<{ id: string }, []>("SELECT id FROM bugs").all();
  let maxNum = 0;
  for (const r of rows) {
    const m = /^BUG-(\d+)$/i.exec(r.id);
    if (m) {
      const n = Number.parseInt(m[1], 10);
      if (n > maxNum) maxNum = n;
    }
  }
  return `BUG-${String(maxNum + 1).padStart(4, "0")}`;
}

function getCounts(db: Database): { open: number; fixed: number; total: number } {
  const openRow = db
    .query<{ c: number }, []>("SELECT COUNT(*) AS c FROM bugs WHERE status = 'open'")
    .get();
  const fixedRow = db
    .query<{ c: number }, []>("SELECT COUNT(*) AS c FROM bugs WHERE status != 'open'")
    .get();
  const open = openRow?.c ?? 0;
  const fixed = fixedRow?.c ?? 0;
  return { open, fixed, total: open + fixed };
}

function corsHeaders(extra?: Record<string, string>): Record<string, string> {
  return {
    "Access-Control-Allow-Origin": "*",
    "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
    "Access-Control-Allow-Headers": "Content-Type, Authorization",
    ...extra,
  };
}

function jsonResponse(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: corsHeaders({ "Content-Type": "application/json; charset=utf-8" }),
  });
}

function renderDashboardHtml(): string {
  return `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Buu's Fury - Central Bug Hub</title>
  <style>
    :root {
      --bg: #0b0d14;
      --panel: #131724;
      --panel-alt: #191f31;
      --border: #26304a;
      --text: #e8edf7;
      --muted: #93a1be;
      --gold: #f59e0b;
      --orange: #f97316;
      --red: #ef4444;
      --green: #22c55e;
      --cyan: #38bdf8;
      --purple: #a855f7;
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Inter, sans-serif;
      background: radial-gradient(circle at top right, #1e1533 0%, var(--bg) 45%);
      color: var(--text);
      min-height: 100vh;
    }
    header {
      border-bottom: 1px solid var(--border);
      background: rgba(11, 13, 20, 0.88);
      backdrop-filter: blur(8px);
      position: sticky;
      top: 0;
      z-index: 10;
    }
    .wrap {
      max-width: 1180px;
      margin: 0 auto;
      padding: 18px 20px;
    }
    .topbar {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      justify-content: space-between;
      gap: 16px;
    }
    .brand {
      display: flex;
      align-items: center;
      gap: 12px;
    }
    .orb {
      width: 38px;
      height: 38px;
      border-radius: 50%;
      background: radial-gradient(circle at 35% 30%, #fde047, #f97316 65%, #b91c1c 100%);
      box-shadow: 0 0 18px rgba(249, 115, 22, 0.55);
      display: grid;
      place-items: center;
      font-weight: 900;
      color: #7f1d1d;
      font-size: 15px;
    }
    h1 {
      margin: 0;
      font-size: 20px;
      letter-spacing: 0.4px;
    }
    .subtitle {
      font-size: 12px;
      color: var(--muted);
    }
    .stats {
      display: flex;
      gap: 10px;
      flex-wrap: wrap;
    }
    .stat {
      background: var(--panel);
      border: 1px solid var(--border);
      border-radius: 10px;
      padding: 8px 14px;
      min-width: 92px;
      text-align: center;
    }
    .stat .num {
      font-size: 20px;
      font-weight: 800;
      line-height: 1.1;
    }
    .stat .lbl {
      font-size: 11px;
      text-transform: uppercase;
      color: var(--muted);
      letter-spacing: 0.6px;
    }
    .stat.open .num { color: var(--orange); }
    .stat.fixed .num { color: var(--green); }
    .stat.total .num { color: var(--cyan); }
    .controls {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      justify-content: space-between;
      gap: 12px;
      margin: 18px 0;
    }
    .tabs {
      display: flex;
      gap: 8px;
    }
    .tab {
      background: var(--panel);
      color: var(--muted);
      border: 1px solid var(--border);
      border-radius: 8px;
      padding: 8px 14px;
      font-weight: 600;
      font-size: 13px;
      cursor: pointer;
    }
    .tab.active {
      background: linear-gradient(135deg, rgba(245, 158, 11, 0.2), rgba(249, 115, 22, 0.12));
      color: var(--gold);
      border-color: var(--gold);
    }
    .refresh-info {
      font-size: 12px;
      color: var(--muted);
    }
    .grid {
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(340px, 1fr));
      gap: 16px;
    }
    .card {
      background: var(--panel);
      border: 1px solid var(--border);
      border-radius: 12px;
      padding: 16px;
      display: flex;
      flex-direction: column;
      gap: 12px;
      transition: border-color 0.15s ease;
    }
    .card:hover { border-color: #3d4e78; }
    .card.fixed { opacity: 0.85; border-color: rgba(34, 197, 94, 0.35); }
    .card-head {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
      flex-wrap: wrap;
    }
    .id-group {
      display: flex;
      align-items: center;
      gap: 8px;
    }
    .bug-id {
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
      font-weight: 800;
      font-size: 14px;
      color: var(--gold);
    }
    .pill {
      font-size: 11px;
      font-weight: 700;
      padding: 3px 8px;
      border-radius: 999px;
      text-transform: uppercase;
      letter-spacing: 0.4px;
    }
    .cat-CRASH, .cat-SOFTLOCK { background: rgba(239, 68, 68, 0.18); color: #fca5a5; border: 1px solid rgba(239, 68, 68, 0.45); }
    .cat-BUG { background: rgba(249, 115, 22, 0.18); color: #fdba74; border: 1px solid rgba(249, 115, 22, 0.45); }
    .cat-VISUAL { background: rgba(168, 85, 247, 0.18); color: #d8b4fe; border: 1px solid rgba(168, 85, 247, 0.45); }
    .cat-UX { background: rgba(56, 189, 248, 0.18); color: #7dd3fc; border: 1px solid rgba(56, 189, 248, 0.45); }
    .status-open { background: rgba(249, 115, 22, 0.16); color: var(--orange); }
    .status-fixed { background: rgba(34, 197, 94, 0.16); color: var(--green); }
    .badges {
      display: flex;
      align-items: center;
      gap: 6px;
    }
    .priority {
      background: rgba(245, 158, 11, 0.18);
      color: var(--gold);
      border: 1px solid rgba(245, 158, 11, 0.45);
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    }
    .votes {
      background: var(--panel-alt);
      color: var(--text);
      border: 1px solid var(--border);
    }
    .note {
      font-size: 14px;
      line-height: 1.45;
      color: var(--text);
      margin: 0;
    }
    .telemetry {
      background: var(--panel-alt);
      border: 1px solid var(--border);
      border-radius: 8px;
      padding: 8px 10px;
      font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
      font-size: 12px;
      color: var(--muted);
      display: grid;
      gap: 4px;
    }
    .telemetry strong { color: var(--cyan); font-weight: 600; }
    .shot-wrap {
      border-radius: 8px;
      overflow: hidden;
      border: 1px solid var(--border);
      background: #07090f;
    }
    .shot-wrap img {
      display: block;
      width: 100%;
      max-height: 200px;
      object-fit: contain;
      image-rendering: pixelated;
    }
    .meta {
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      gap: 8px;
      font-size: 12px;
      color: var(--muted);
    }
    .meta a {
      color: var(--cyan);
      text-decoration: none;
    }
    .meta a:hover { text-decoration: underline; }
    .resolution {
      background: rgba(34, 197, 94, 0.1);
      border: 1px solid rgba(34, 197, 94, 0.35);
      border-radius: 8px;
      padding: 8px 10px;
      font-size: 13px;
      color: #bbf7d0;
    }
    .empty {
      grid-column: 1 / -1;
      text-align: center;
      padding: 48px 20px;
      color: var(--muted);
      background: var(--panel);
      border: 1px dashed var(--border);
      border-radius: 12px;
    }
  </style>
</head>
<body>
  <header>
    <div class="wrap topbar">
      <div class="brand">
        <div class="orb">4&#9733;</div>
        <div>
          <h1>Buu's Fury Central Bug Hub</h1>
          <div class="subtitle">Multi-Client Telemetry, Auto-Triage &amp; Live Resolution Board</div>
        </div>
      </div>
      <div class="stats">
        <div class="stat open"><div class="num" id="stat-open">0</div><div class="lbl">Open</div></div>
        <div class="stat fixed"><div class="num" id="stat-fixed">0</div><div class="lbl">Fixed</div></div>
        <div class="stat total"><div class="num" id="stat-total">0</div><div class="lbl">Total</div></div>
      </div>
    </div>
  </header>

  <main class="wrap">
    <div class="controls">
      <div class="tabs">
        <button class="tab active" data-filter="all">All Tickets</button>
        <button class="tab" data-filter="open">Open Queue</button>
        <button class="tab" data-filter="fixed">Fixed / Cleared</button>
      </div>
      <div class="refresh-info" id="refresh-info">Syncing live board...</div>
    </div>
    <section class="grid" id="board"></section>
  </main>

  <script>
    let currentFilter = "all";
    const boardEl = document.getElementById("board");
    const refreshEl = document.getElementById("refresh-info");

    function esc(s) {
      return String(s ?? "")
        .replace(/&/g, "&amp;")
        .replace(/</g, "&lt;")
        .replace(/>/g, "&gt;")
        .replace(/"/g, "&quot;");
    }

    function fmtMap(t) {
      const m = Array.isArray(t && t.map) ? t.map : [0, 0, 0];
      return "(" + m.join(", ") + ")";
    }

    function fmtPos(t) {
      const p = Array.isArray(t && t.player_pixels) ? t.player_pixels : [0, 0];
      return "(" + p[0] + ", " + p[1] + ")";
    }

    function fmtPair(arr) {
      return Array.isArray(arr) && arr.length >= 2 ? arr[0] + "/" + arr[1] : "n/a";
    }

    function renderBugs(bugs) {
      if (!bugs.length) {
        boardEl.innerHTML = '<div class="empty">No bug tickets match this filter. Power level is over 9000.</div>';
        return;
      }
      boardEl.innerHTML = bugs.map((b) => {
        const t = b.telemetry || {};
        const cat = esc(b.category || "BUG");
        const status = b.status === "open" ? "open" : "fixed";
        const shotHtml = b.screenshot_path
          ? '<div class="shot-wrap"><a href="/data/' + esc(b.screenshot_path) + '" target="_blank" rel="noopener"><img src="/data/' + esc(b.screenshot_path) + '" alt="' + esc(b.id) + ' screenshot" loading="lazy" /></a></div>'
          : "";
        const saveLink = b.save_path
          ? '<a href="/data/' + esc(b.save_path) + '" download>Download .eep save</a>'
          : "<span>No save</span>";
        const resHtml = b.resolution
          ? '<div class="resolution"><strong>Resolved:</strong> ' + esc(b.resolution) + '</div>'
          : "";
        return (
          '<article class="card ' + status + '">' +
            '<div class="card-head">' +
              '<div class="id-group">' +
                '<span class="bug-id">' + esc(b.id) + '</span>' +
                '<span class="pill cat-' + cat + '">' + cat + '</span>' +
                '<span class="pill status-' + status + '">' + status + '</span>' +
              '</div>' +
              '<div class="badges">' +
                '<span class="pill priority">P' + esc(b.priority_score) + '</span>' +
                '<span class="pill votes">' + esc(b.votes) + 'x</span>' +
              '</div>' +
            '</div>' +
            '<p class="note">' + esc(b.note || "(no note)") + '</p>' +
            '<div class="telemetry">' +
              '<div><strong>MAP</strong> ' + esc(fmtMap(t)) + ' &middot; <strong>SCR</strong> ' + esc(t.screen || "Unknown") + ' &middot; <strong>POS</strong> ' + esc(fmtPos(t)) + '</div>' +
              '<div><strong>HP</strong> ' + esc(fmtPair(t.hp)) + ' &middot; <strong>KI</strong> ' + esc(fmtPair(t.ki)) + ' &middot; <strong>TECH</strong> ' + esc(t.active_technique ?? "n/a") + '</div>' +
            '</div>' +
            shotHtml +
            resHtml +
            '<div class="meta">' +
              '<span>Reporters: ' + esc((b.reporters || []).join(", ") || "anonymous") + ' (' + esc((b.platforms || []).join(", ") || "unknown") + ')</span>' +
              saveLink +
            '</div>' +
          '</article>'
        );
      }).join("");
    }

    async function loadBoard() {
      const qs = currentFilter === "all" ? "" : "?status=" + encodeURIComponent(currentFilter);
      try {
        const res = await fetch("/api/bugs" + qs);
        const data = await res.json();
        document.getElementById("stat-open").textContent = data.counts?.open ?? 0;
        document.getElementById("stat-fixed").textContent = data.counts?.fixed ?? 0;
        document.getElementById("stat-total").textContent = data.counts?.total ?? 0;
        renderBugs(data.bugs || []);
        refreshEl.textContent = "Last synced: " + new Date().toLocaleTimeString();
      } catch (err) {
        refreshEl.textContent = "Sync failed: " + err;
      }
    }

    document.querySelectorAll(".tab").forEach((btn) => {
      btn.addEventListener("click", () => {
        document.querySelectorAll(".tab").forEach((b) => b.classList.remove("active"));
        btn.classList.add("active");
        currentFilter = btn.dataset.filter || "all";
        loadBoard();
      });
    });

    loadBoard();
    setInterval(loadBoard, 10000);
  </script>
</body>
</html>`;
}

export function createBugHub(options: BugHubOptions = {}) {
  const dataDir = resolve(options.dataDir ?? join(process.cwd(), "data"));
  const shotsDir = join(dataDir, "shots");
  const savesDir = join(dataDir, "saves");
  mkdirSync(shotsDir, { recursive: true });
  mkdirSync(savesDir, { recursive: true });

  const dbPath = options.dbPath ?? join(dataDir, "bugs.sqlite");
  const db = new Database(dbPath, { create: true });

  db.exec(`
    CREATE TABLE IF NOT EXISTS bugs (
      id TEXT PRIMARY KEY,
      signature TEXT NOT NULL,
      status TEXT NOT NULL DEFAULT 'open',
      category TEXT NOT NULL DEFAULT 'BUG',
      note TEXT NOT NULL DEFAULT '',
      votes INTEGER NOT NULL DEFAULT 1,
      reporters_json TEXT NOT NULL DEFAULT '[]',
      platforms_json TEXT NOT NULL DEFAULT '[]',
      telemetry_json TEXT NOT NULL DEFAULT '{}',
      screenshot_path TEXT,
      save_path TEXT,
      priority_score INTEGER NOT NULL DEFAULT 3,
      created_at INTEGER NOT NULL,
      updated_at INTEGER NOT NULL,
      fixed_at INTEGER,
      resolution TEXT
    );
    CREATE INDEX IF NOT EXISTS idx_bugs_status_sig ON bugs(status, signature);
    CREATE INDEX IF NOT EXISTS idx_bugs_sort ON bugs(status, priority_score DESC, updated_at DESC);
  `);

  const fetchImpl = options.fetchFn ?? fetch;
  const bugsWebhookUrl = options.bugsWebhookUrl ?? process.env.BUUS_DISCORD_BUGS_WEBHOOK ?? "";
  const changelogWebhookUrl =
    options.changelogWebhookUrl ?? process.env.BUUS_DISCORD_CHANGELOG_WEBHOOK ?? "";
  const hubPublicUrl = options.hubPublicUrl ?? process.env.BUUS_BUG_HUB_PUBLIC_URL ?? "";

  async function postWebhook(url: string, payload: unknown): Promise<void> {
    if (!url) return;
    try {
      await fetchImpl(url, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      });
    } catch {
      // Webhook errors must not break bug ingestion or resolution.
    }
  }

  function writeArtifact(dir: string, filename: string, base64Data: string): string {
    const buf = Buffer.from(stripDataUri(base64Data), "base64");
    const target = join(dir, filename);
    writeFileSync(target, buf);
    return target;
  }

  const server = Bun.serve({
    port: options.port ?? Number(process.env.PORT ?? 8787),
    hostname: options.hostname ?? process.env.HOST ?? "0.0.0.0",
    async fetch(req: Request): Promise<Response> {
      const url = new URL(req.url);
      const { pathname } = url;

      if (req.method === "OPTIONS") {
        return new Response(null, { status: 204, headers: corsHeaders() });
      }

      if (req.method === "GET" && pathname === "/") {
        return new Response(renderDashboardHtml(), {
          status: 200,
          headers: { "Content-Type": "text/html; charset=utf-8" },
        });
      }

      if (req.method === "GET" && pathname === "/api/health") {
        const counts = getCounts(db);
        return jsonResponse({ ok: true, ...counts });
      }

      if (req.method === "GET" && pathname === "/api/bugs") {
        const statusParam = url.searchParams.get("status");
        const sinceParam = url.searchParams.get("since");

        const clauses: string[] = [];
        const params: (string | number)[] = [];

        if (statusParam === "open" || statusParam === "fixed") {
          clauses.push("status = ?");
          params.push(statusParam);
        }
        if (sinceParam !== null && sinceParam.trim() !== "") {
          const sinceEpoch = Number.parseInt(sinceParam, 10);
          if (Number.isFinite(sinceEpoch)) {
            clauses.push("updated_at >= ?");
            params.push(sinceEpoch);
          }
        }

        const whereSql = clauses.length > 0 ? `WHERE ${clauses.join(" AND ")}` : "";
        const sql = `
          SELECT * FROM bugs
          ${whereSql}
          ORDER BY (status = 'open') DESC, priority_score DESC, updated_at DESC
        `;
        const rows = db.query<RawBugRow, (string | number)[]>(sql).all(...params);
        const bugs = rows.map(rowToRecord);
        return jsonResponse({
          bugs,
          counts: getCounts(db),
          server_time: Math.floor(Date.now() / 1000),
        });
      }

      if (req.method === "POST" && pathname === "/api/bugs") {
        let body: Record<string, unknown>;
        try {
          body = (await req.json()) as Record<string, unknown>;
        } catch {
          return jsonResponse({ error: "Invalid JSON payload" }, 400);
        }

        const category = normalizeCategory(typeof body.category === "string" ? body.category : "BUG");
        const note = typeof body.note === "string" ? body.note.trim() : "";
        const reporter =
          typeof body.reporter === "string" && body.reporter.trim()
            ? body.reporter.trim()
            : "anonymous";
        const platform =
          typeof body.platform === "string" && body.platform.trim()
            ? body.platform.trim()
            : "unknown";
        const telemetry: BugTelemetry =
          body.telemetry && typeof body.telemetry === "object"
            ? (body.telemetry as BugTelemetry)
            : {};
        const screenshotB64 =
          typeof body.screenshot_base64 === "string" && body.screenshot_base64.trim()
            ? body.screenshot_base64.trim()
            : null;
        const saveB64 =
          typeof body.save_base64 === "string" && body.save_base64.trim()
            ? body.save_base64.trim()
            : null;

        const signature = computeSignature({ telemetry, category, note });
        const now = Math.floor(Date.now() / 1000);

        const existing = db
          .query<RawBugRow, [string]>(
            "SELECT * FROM bugs WHERE status = 'open' AND signature = ? LIMIT 1",
          )
          .get(signature);

        if (existing) {
          const votes = existing.votes + 1;
          const reporters = safeJsonParse<string[]>(existing.reporters_json, []);
          if (!reporters.includes(reporter)) reporters.push(reporter);
          const platforms = safeJsonParse<string[]>(existing.platforms_json, []);
          if (!platforms.includes(platform)) platforms.push(platform);
          const priorityScore = computePriorityScore(existing.category, votes);

          let savePath = existing.save_path;
          if (saveB64) {
            writeArtifact(savesDir, `${existing.id}.eep`, saveB64);
            savePath = `saves/${existing.id}.eep`;
          }

          let screenshotPath = existing.screenshot_path;
          if (screenshotB64) {
            writeArtifact(shotsDir, `${existing.id}.png`, screenshotB64);
            screenshotPath = `shots/${existing.id}.png`;
          }

          db.query(
            `UPDATE bugs
             SET votes = ?, reporters_json = ?, platforms_json = ?, priority_score = ?,
                 save_path = ?, screenshot_path = ?, updated_at = ?
             WHERE id = ?`,
          ).run(
            votes,
            JSON.stringify(reporters),
            JSON.stringify(platforms),
            priorityScore,
            savePath,
            screenshotPath,
            now,
            existing.id,
          );

          const updated = db
            .query<RawBugRow, [string]>("SELECT * FROM bugs WHERE id = ?")
            .get(existing.id)!;

          return jsonResponse({
            id: existing.id,
            merged: true,
            votes,
            priority_score: priorityScore,
            bug: rowToRecord(updated),
          });
        }

        const id = nextBugId(db);
        let screenshotPath: string | null = null;
        let savePath: string | null = null;

        if (screenshotB64) {
          writeArtifact(shotsDir, `${id}.png`, screenshotB64);
          screenshotPath = `shots/${id}.png`;
        }
        if (saveB64) {
          writeArtifact(savesDir, `${id}.eep`, saveB64);
          savePath = `saves/${id}.eep`;
        }

        const priorityScore = computePriorityScore(category, 1);
        const reporters = [reporter];
        const platforms = [platform];

        db.query(
          `INSERT INTO bugs (
            id, signature, status, category, note, votes,
            reporters_json, platforms_json, telemetry_json,
            screenshot_path, save_path, priority_score,
            created_at, updated_at, fixed_at, resolution
          ) VALUES (?, ?, 'open', ?, ?, 1, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL)`,
        ).run(
          id,
          signature,
          category,
          note,
          JSON.stringify(reporters),
          JSON.stringify(platforms),
          JSON.stringify(telemetry),
          screenshotPath,
          savePath,
          priorityScore,
          now,
          now,
        );

        const created = db.query<RawBugRow, [string]>("SELECT * FROM bugs WHERE id = ?").get(id)!;
        const record = rowToRecord(created);

        if (bugsWebhookUrl) {
          await postWebhook(bugsWebhookUrl, buildNewBugWebhookPayload(record, hubPublicUrl));
        }

        return jsonResponse(
          {
            id,
            merged: false,
            votes: 1,
            priority_score: priorityScore,
            bug: record,
          },
          201,
        );
      }

      const fixMatch = /^\/api\/bugs\/([^/]+)\/fix$/.exec(pathname);
      if (req.method === "POST" && fixMatch) {
        const bugId = decodeURIComponent(fixMatch[1]);
        let body: Record<string, unknown> = {};
        try {
          body = (await req.json()) as Record<string, unknown>;
        } catch {
          return jsonResponse({ error: "Invalid JSON payload" }, 400);
        }

        const resolution =
          typeof body.resolution === "string" && body.resolution.trim()
            ? body.resolution.trim()
            : "Fixed";
        const fixer = typeof body.fixer === "string" ? body.fixer.trim() : undefined;

        const existing = db
          .query<RawBugRow, [string]>("SELECT * FROM bugs WHERE id = ?")
          .get(bugId);
        if (!existing) {
          return jsonResponse({ error: `Bug ${bugId} not found` }, 404);
        }

        const now = Math.floor(Date.now() / 1000);
        db.query(
          `UPDATE bugs
           SET status = 'fixed', resolution = ?, fixed_at = ?, updated_at = ?
           WHERE id = ?`,
        ).run(resolution, now, now, bugId);

        const updated = db
          .query<RawBugRow, [string]>("SELECT * FROM bugs WHERE id = ?")
          .get(bugId)!;
        const record = rowToRecord(updated);

        const payload = buildResolvedBugWebhookPayload(record, fixer, hubPublicUrl);
        const webhookTargets = new Set<string>();
        if (bugsWebhookUrl) webhookTargets.add(bugsWebhookUrl);
        if (changelogWebhookUrl) webhookTargets.add(changelogWebhookUrl);
        for (const target of webhookTargets) {
          await postWebhook(target, payload);
        }

        return jsonResponse({
          ok: true,
          id: bugId,
          status: "fixed",
          resolution,
          fixed_at: now,
          bug: record,
        });
      }

      const shotMatch = /^\/data\/shots\/([^/]+)$/.exec(pathname);
      if (req.method === "GET" && shotMatch) {
        const file = basename(decodeURIComponent(shotMatch[1]));
        const fullPath = join(shotsDir, file);
        if (!existsSync(fullPath)) return new Response("Not found", { status: 404 });
        return new Response(Bun.file(fullPath), {
          headers: corsHeaders({ "Content-Type": "image/png" }),
        });
      }

      const saveMatch = /^\/data\/saves\/([^/]+)$/.exec(pathname);
      if (req.method === "GET" && saveMatch) {
        const file = basename(decodeURIComponent(saveMatch[1]));
        const fullPath = join(savesDir, file);
        if (!existsSync(fullPath)) return new Response("Not found", { status: 404 });
        return new Response(Bun.file(fullPath), {
          headers: corsHeaders({ "Content-Type": "application/octet-stream" }),
        });
      }

      return jsonResponse({ error: "Not found" }, 404);
    },
  });

  return {
    server,
    db,
    url: `http://127.0.0.1:${server.port}`,
    close() {
      server.stop(true);
      db.close();
    },
  };
}

if (import.meta.main) {
  const hub = createBugHub();
  console.log(`[bug-hub] listening on http://${hub.server.hostname}:${hub.server.port}`);
}
