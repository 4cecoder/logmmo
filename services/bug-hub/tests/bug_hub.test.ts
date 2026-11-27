import { afterEach, describe, expect, test } from "bun:test";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createBugHub } from "../src/server";
import {
  buildNewBugWebhookPayload,
  buildResolvedBugWebhookPayload,
  computePriorityScore,
  computeSignature,
} from "../src/triage";

const TINY_PNG_B64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO7+f9sAAAAASUVORK5CYII=";
const SAVE_A_B64 = Buffer.from("BUUS-SAVE-V1-ALPHA").toString("base64");
const SAVE_B_B64 = Buffer.from("BUUS-SAVE-V2-LATEST").toString("base64");

let cleanupDirs: string[] = [];
let activeHubs: Array<{ close: () => void }> = [];

function spawnTestHub(extra: {
  bugsWebhookUrl?: string;
  changelogWebhookUrl?: string;
  fetchFn?: typeof fetch;
} = {}) {
  const dir = mkdtempSync(join(tmpdir(), "buus-bug-hub-test-"));
  cleanupDirs.push(dir);
  const hub = createBugHub({
    dataDir: dir,
    dbPath: join(dir, "test.sqlite"),
    port: 0,
    hostname: "127.0.0.1",
    hubPublicUrl: "https://bugs.example.test",
    ...extra,
  });
  activeHubs.push(hub);
  return { hub, dir };
}

afterEach(() => {
  for (const h of activeHubs) h.close();
  activeHubs = [];
  for (const d of cleanupDirs) rmSync(d, { recursive: true, force: true });
  cleanupDirs = [];
});

describe("triage helpers", () => {
  test("computes deterministic signatures regardless of stopwords and punctuation", () => {
    const sig1 = computeSignature({
      category: "bug",
      note: "When I open a chest, the character doesn't raise the item above head!",
      telemetry: { screen: "Field", map: [1, 11, 1] },
    });
    const sig2 = computeSignature({
      category: "BUG",
      note: "chest open character raise item head",
      telemetry: { screen: "field", map: [1, 11, 1] },
    });
    expect(sig1).toBe(sig2);
  });

  test("computes severity x votes priority score", () => {
    expect(computePriorityScore("CRASH", 1)).toBe(5);
    expect(computePriorityScore("SOFTLOCK", 2)).toBe(10);
    expect(computePriorityScore("BUG", 3)).toBe(9);
    expect(computePriorityScore("VISUAL", 2)).toBe(4);
    expect(computePriorityScore("UX", 4)).toBe(4);
  });

  test("formats Discord embeds for new and resolved bugs", () => {
    const crashBug = {
      id: "BUG-0001",
      signature: "CRASH|field|2,5,0|portal,warp",
      status: "open",
      category: "CRASH",
      note: "Instant crash entering portal warp",
      votes: 2,
      reporters: ["Goku", "Vegeta"],
      platforms: ["pc-macos", "android"],
      telemetry: {
        screen: "Field",
        map: [2, 5, 0],
        player_pixels: [120, 88],
        hp: [100, 150],
        ki: [50, 90],
        active_technique: 7,
      },
      screenshot_path: "shots/BUG-0001.png",
      save_path: "saves/BUG-0001.eep",
      priority_score: 10,
      created_at: 1700000000,
      updated_at: 1700000010,
      fixed_at: null,
      resolution: null,
    };

    const newPayload = buildNewBugWebhookPayload(crashBug, "https://bugs.example.test");
    expect(newPayload.embeds).toHaveLength(1);
    expect(newPayload.embeds[0].color).toBe(0xef4444);
    expect(newPayload.embeds[0].title).toContain("BUG-0001");
    expect(newPayload.embeds[0].image?.url).toBe("https://bugs.example.test/data/shots/BUG-0001.png");

    const visualPayload = buildNewBugWebhookPayload(
      { ...crashBug, category: "VISUAL", priority_score: 2 },
      "https://bugs.example.test",
    );
    expect(visualPayload.embeds[0].color).toBe(0xf97316);

    const fixedPayload = buildResolvedBugWebhookPayload(
      {
        ...crashBug,
        status: "fixed",
        fixed_at: 1700000100,
        resolution: "Guarded null portal destination pointer",
      },
      "Trunks",
      "https://bugs.example.test",
    );
    expect(fixedPayload.embeds[0].color).toBe(0x22c55e);
    expect(fixedPayload.embeds[0].title).toContain("RESOLVED");
    expect(fixedPayload.embeds[0].description).toContain("Guarded null portal destination pointer");
    expect(fixedPayload.embeds[0].fields.some((f) => f.name === "Fixed By" && f.value === "Trunks")).toBe(true);
  });
});

describe("bug-hub HTTP API", () => {
  test("creates bugs, persists screenshot & save, and reports health counts", async () => {
    const webhookCalls: Array<{ url: string; body: unknown }> = [];
    const mockFetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      webhookCalls.push({
        url: String(input),
        body: init?.body ? JSON.parse(String(init.body)) : null,
      });
      return new Response(null, { status: 204 });
    }) as typeof fetch;

    const { hub, dir } = spawnTestHub({
      bugsWebhookUrl: "https://discord.test/bugs",
      fetchFn: mockFetch,
    });

    const res = await fetch(`${hub.url}/api/bugs`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        category: "CRASH",
        note: "Game freezes entering West City shop",
        reporter: "Gohan",
        platform: "pc-macos",
        telemetry: { screen: "Field", map: [1, 4, 0], player_pixels: [64, 96], hp: [120, 120] },
        screenshot_base64: TINY_PNG_B64,
        save_base64: SAVE_A_B64,
      }),
    });

    expect(res.status).toBe(201);
    const data = (await res.json()) as {
      id: string;
      merged: boolean;
      votes: number;
      priority_score: number;
    };
    expect(data.id).toBe("BUG-0001");
    expect(data.merged).toBe(false);
    expect(data.votes).toBe(1);
    expect(data.priority_score).toBe(5);

    expect(existsSync(join(dir, "shots", "BUG-0001.png"))).toBe(true);
    expect(readFileSync(join(dir, "saves", "BUG-0001.eep"), "utf-8")).toBe("BUUS-SAVE-V1-ALPHA");
    expect(webhookCalls).toHaveLength(1);
    expect(webhookCalls[0].url).toBe("https://discord.test/bugs");

    const health = (await (await fetch(`${hub.url}/api/health`)).json()) as {
      ok: boolean;
      open: number;
      fixed: number;
      total: number;
    };
    expect(health).toEqual({ ok: true, open: 1, fixed: 0, total: 1 });
  });

  test("deduplicates open bugs, increments votes, updates priority, and keeps latest save", async () => {
    const { hub, dir } = spawnTestHub();

    const first = await fetch(`${hub.url}/api/bugs`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        category: "BUG",
        note: "Inventory menu does not open on PC",
        reporter: "Goku",
        platform: "pc-windows",
        telemetry: { screen: "Pause", map: [1, 11, 1] },
        save_base64: SAVE_A_B64,
      }),
    });
    const firstJson = (await first.json()) as { id: string; merged: boolean; priority_score: number };
    expect(firstJson.id).toBe("BUG-0001");
    expect(firstJson.merged).toBe(false);
    expect(firstJson.priority_score).toBe(3);

    const dup = await fetch(`${hub.url}/api/bugs`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        category: "BUG",
        note: "The inventory menu will not open when on pc!",
        reporter: "Piccolo",
        platform: "android",
        telemetry: { screen: "Pause", map: [1, 11, 1] },
        save_base64: SAVE_B_B64,
      }),
    });
    const dupJson = (await dup.json()) as {
      id: string;
      merged: boolean;
      votes: number;
      priority_score: number;
      bug: { reporters: string[]; platforms: string[] };
    };
    expect(dupJson.id).toBe("BUG-0001");
    expect(dupJson.merged).toBe(true);
    expect(dupJson.votes).toBe(2);
    expect(dupJson.priority_score).toBe(6);
    expect(dupJson.bug.reporters).toEqual(["Goku", "Piccolo"]);
    expect(dupJson.bug.platforms).toEqual(["pc-windows", "android"]);
    expect(readFileSync(join(dir, "saves", "BUG-0001.eep"), "utf-8")).toBe("BUUS-SAVE-V2-LATEST");
  });

  test("sorts board by open status, then severity x votes priority score", async () => {
    const { hub } = spawnTestHub();

    // 1. UX bug (priority 1)
    await fetch(`${hub.url}/api/bugs`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        category: "UX",
        note: "Font spacing slightly tight",
        telemetry: { screen: "Title", map: [0, 0, 0] },
      }),
    });

    // 2. CRASH bug (priority 5)
    await fetch(`${hub.url}/api/bugs`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        category: "CRASH",
        note: "Segfault on Buu boss phase transition",
        telemetry: { screen: "Field", map: [3, 9, 2] },
      }),
    });

    // 3. BUG reported twice (3 * 2 = priority 6 -> should beat 1-vote CRASH)
    for (const reporter of ["Player1", "Player2"]) {
      await fetch(`${hub.url}/api/bugs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          category: "BUG",
          note: "Ki blast clips through cave boulder",
          reporter,
          telemetry: { screen: "Field", map: [2, 3, 1] },
        }),
      });
    }

    const listRes = await fetch(`${hub.url}/api/bugs`);
    const listJson = (await listRes.json()) as {
      bugs: Array<{ id: string; category: string; priority_score: number }>;
    };
    expect(listJson.bugs.map((b) => [b.id, b.priority_score])).toEqual([
      ["BUG-0003", 6],
      ["BUG-0002", 5],
      ["BUG-0001", 1],
    ]);
  });

  test("resolves bugs, fires webhooks, and supports ?status= and ?since= delta sync", async () => {
    const webhookCalls: Array<{ url: string; body: { embeds: Array<{ color: number }> } }> = [];
    const mockFetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      webhookCalls.push({
        url: String(input),
        body: JSON.parse(String(init?.body)),
      });
      return new Response(null, { status: 204 });
    }) as typeof fetch;

    const { hub } = spawnTestHub({
      bugsWebhookUrl: "https://discord.test/bugs",
      changelogWebhookUrl: "https://discord.test/changelog",
      fetchFn: mockFetch,
    });

    await fetch(`${hub.url}/api/bugs`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        category: "SOFTLOCK",
        note: "Stuck behind locked temple gate",
        telemetry: { screen: "Field", map: [1, 7, 0] },
      }),
    });

    // Backdate BUG-0001 updated_at so we can deterministically test ?since=
    hub.db.query("UPDATE bugs SET updated_at = 1700000000 WHERE id = 'BUG-0001'").run();

    await fetch(`${hub.url}/api/bugs`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        category: "VISUAL",
        note: "Water tile palette flickers near bridge",
        telemetry: { screen: "Field", map: [1, 8, 0] },
      }),
    });

    const deltaRes = await fetch(`${hub.url}/api/bugs?since=1700000100`);
    const deltaJson = (await deltaRes.json()) as { bugs: Array<{ id: string }> };
    expect(deltaJson.bugs.map((b) => b.id)).toEqual(["BUG-0002"]);

    const fixRes = await fetch(`${hub.url}/api/bugs/BUG-0001/fix`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        resolution: "Unlocked gate trigger after defeating guardian",
        fixer: "fource",
      }),
    });
    expect(fixRes.status).toBe(200);
    const fixJson = (await fixRes.json()) as { ok: boolean; status: string; resolution: string };
    expect(fixJson.ok).toBe(true);
    expect(fixJson.status).toBe("fixed");
    expect(fixJson.resolution).toBe("Unlocked gate trigger after defeating guardian");

    // 2 webhooks for creation (BUG-0001, BUG-0002) + 2 webhooks for fix (bugs + changelog)
    expect(webhookCalls).toHaveLength(4);
    expect(webhookCalls[2].url).toBe("https://discord.test/bugs");
    expect(webhookCalls[2].body.embeds[0].color).toBe(0x22c55e);
    expect(webhookCalls[3].url).toBe("https://discord.test/changelog");

    const openOnly = (await (await fetch(`${hub.url}/api/bugs?status=open`)).json()) as {
      bugs: Array<{ id: string }>;
    };
    expect(openOnly.bugs.map((b) => b.id)).toEqual(["BUG-0002"]);

    const fixedOnly = (await (await fetch(`${hub.url}/api/bugs?status=fixed`)).json()) as {
      bugs: Array<{ id: string }>;
    };
    expect(fixedOnly.bugs.map((b) => b.id)).toEqual(["BUG-0001"]);

    // Dashboard HTML smoke check
    const htmlRes = await fetch(`${hub.url}/`);
    expect(htmlRes.status).toBe(200);
    expect(htmlRes.headers.get("content-type")).toContain("text/html");
    const html = await htmlRes.text();
    expect(html).toContain("Buu's Fury Central Bug Hub");
  });
});
