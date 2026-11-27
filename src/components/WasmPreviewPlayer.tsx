"use client";

import { useEffect, useRef, useState } from "react";
import {
  Cpu,
  Gamepad2,
  Maximize2,
  Monitor,
  Package,
  Play,
  RotateCcw,
  Smartphone,
} from "lucide-react";
import type { RomInfo } from "@/lib/logmmoWasm";

// Exact GBA button bitmask matching crates/formats/src/input.rs (GameButton)
const BTN_A = 1 << 0;
const BTN_B = 1 << 1;
const BTN_SELECT = 1 << 2;
const BTN_START = 1 << 3;
const BTN_RIGHT = 1 << 4;
const BTN_LEFT = 1 << 5;
const BTN_UP = 1 << 6;
const BTN_DOWN = 1 << 7;
const BTN_R = 1 << 8;
const BTN_L = 1 << 9;

const KEY_TO_BIT: Record<string, number> = {
  ArrowUp: BTN_UP,
  KeyW: BTN_UP,
  ArrowDown: BTN_DOWN,
  KeyS: BTN_DOWN,
  ArrowLeft: BTN_LEFT,
  KeyA: BTN_LEFT,
  ArrowRight: BTN_RIGHT,
  KeyD: BTN_RIGHT,
  KeyZ: BTN_A,
  KeyJ: BTN_A,
  Space: BTN_A,
  KeyX: BTN_B,
  KeyK: BTN_B,
  KeyQ: BTN_L,
  KeyE: BTN_R,
  Tab: BTN_SELECT,
  KeyC: BTN_SELECT,
  Enter: BTN_START,
  Escape: BTN_START,
};

interface TechniqueSpec {
  name: string;
  cost: number;
  color: string;
  beam: boolean;
  speed: number;
  radius: number;
}

const TECHNIQUES: TechniqueSpec[] = [
  { name: "ENERGY BLAST", cost: 10, color: "#fbbf24", beam: false, speed: 240, radius: 5 },
  { name: "KAMEHAMEHA", cost: 24, color: "#38bdf8", beam: true, speed: 290, radius: 9 },
  { name: "BIG BANG", cost: 30, color: "#c084fc", beam: false, speed: 175, radius: 11 },
  { name: "MASENKOHA", cost: 20, color: "#facc15", beam: true, speed: 265, radius: 7 },
];

type PreviewScreen = "title" | "arena" | "controls";

interface Projectile {
  x: number;
  y: number;
  vx: number;
  vy: number;
  life: number;
  color: string;
  radius: number;
  beam: boolean;
}

interface Spark {
  x: number;
  y: number;
  vx: number;
  vy: number;
  life: number;
  maxLife: number;
  color: string;
}

interface KiOrb {
  x: number;
  y: number;
  phase: number;
}

interface Props {
  rom: RomInfo | null;
  previewActive: boolean;
  onStartPreview: () => void;
  onPackObb: () => void;
  packingObb: boolean;
  scanlines: boolean;
  onToggleScanlines: () => void;
}

function pollGamepadBits(): number {
  if (typeof navigator === "undefined" || typeof navigator.getGamepads !== "function") {
    return 0;
  }
  const pads = navigator.getGamepads();
  let bits = 0;
  for (const pad of pads) {
    if (!pad) continue;
    const pressed = (idx: number) => Boolean(pad.buttons[idx]?.pressed);
    const ax = pad.axes[0] ?? 0;
    const ay = pad.axes[1] ?? 0;
    if (pressed(0)) bits |= BTN_A;
    if (pressed(1)) bits |= BTN_B;
    if (pressed(4)) bits |= BTN_L;
    if (pressed(5)) bits |= BTN_R;
    if (pressed(8)) bits |= BTN_SELECT;
    if (pressed(9)) bits |= BTN_START;
    if (pressed(12) || ay < -0.45) bits |= BTN_UP;
    if (pressed(13) || ay > 0.45) bits |= BTN_DOWN;
    if (pressed(14) || ax < -0.45) bits |= BTN_LEFT;
    if (pressed(15) || ax > 0.45) bits |= BTN_RIGHT;
  }
  return bits;
}

export function WasmPreviewPlayer({
  rom,
  previewActive,
  onStartPreview,
  onPackObb,
  packingObb,
  scanlines,
  onToggleScanlines,
}: Props) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const introCanvasRef = useRef<HTMLCanvasElement | null>(null);

  const [gamepadName, setGamepadName] = useState<string | null>(null);
  const [showTouchPad, setShowTouchPad] = useState(false);
  const [fpsDisplay, setFpsDisplay] = useState(60);
  const [inputDisplayBits, setInputDisplayBits] = useState(0);

  const keyBitsRef = useRef(0);
  const touchMapRef = useRef<Map<number, number>>(new Map());
  const touchBitsRef = useRef(0);
  const resetSignalRef = useRef(0);

  // Auto-enable on-screen touch pad on coarse pointer devices.
  useEffect(() => {
    if (typeof window !== "undefined" && window.matchMedia?.("(pointer: coarse)").matches) {
      setShowTouchPad(true);
    }
  }, []);

  // Build offscreen 240x160 GBA intro canvas if WASM carved it from dbz.gba.
  useEffect(() => {
    if (!rom?.introRgba) {
      introCanvasRef.current = null;
      return;
    }
    const off = document.createElement("canvas");
    off.width = 240;
    off.height = 160;
    const ctx = off.getContext("2d");
    if (ctx) {
      ctx.putImageData(new ImageData(rom.introRgba, 240, 160), 0, 0);
      introCanvasRef.current = off;
    }
  }, [rom]);

  // Detect Web Gamepad API controllers
  useEffect(() => {
    const onConnect = (e: GamepadEvent) => setGamepadName(e.gamepad.id);
    const onDisconnect = () => setGamepadName(null);
    window.addEventListener("gamepadconnected", onConnect);
    window.addEventListener("gamepaddisconnected", onDisconnect);
    return () => {
      window.removeEventListener("gamepadconnected", onConnect);
      window.removeEventListener("gamepaddisconnected", onDisconnect);
    };
  }, []);

  // Keyboard bindings when preview shell is active
  useEffect(() => {
    const syncTouchClear = () => {
      keyBitsRef.current = 0;
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (!previewActive) return;
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA")) {
        return;
      }
      const bit = KEY_TO_BIT[e.code];
      if (!bit) return;
      e.preventDefault();
      keyBitsRef.current |= bit;
    };
    const onKeyUp = (e: KeyboardEvent) => {
      const bit = KEY_TO_BIT[e.code];
      if (!bit) return;
      keyBitsRef.current &= ~bit;
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", syncTouchClear);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", syncTouchClear);
      keyBitsRef.current = 0;
    };
  }, [previewActive]);

  // 60 FPS 426x240 HD Widescreen Preview & Interactive Shell Loop
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let raf = 0;
    let lastTime = performance.now();
    let fpsAccum = 0;
    let fpsFrames = 0;
    let prevBits = 0;
    let localResetCounter = resetSignalRef.current;

    const sim = {
      screen: "title" as PreviewScreen,
      menuCursor: 0,
      paused: false,
      pauseCursor: 0,
      px: 213,
      py: 138,
      fx: 1,
      fy: 0,
      hp: 100,
      ki: 100,
      ssj: false,
      techIdx: 0,
      punchTimer: 0,
      score: 0,
      tick: 0,
      projectiles: [] as Projectile[],
      sparks: [] as Spark[],
      orbs: [
        { x: 96, y: 104, phase: 0.2 },
        { x: 330, y: 106, phase: 1.7 },
        { x: 130, y: 186, phase: 3.1 },
        { x: 300, y: 182, phase: 4.4 },
      ] as KiOrb[],
    };

    const spawnSparks = (x: number, y: number, color: string, count: number) => {
      for (let i = 0; i < count; i++) {
        const ang = (Math.PI * 2 * i) / count + sim.tick * 0.13;
        const spd = 45 + (i % 3) * 35;
        sim.sparks.push({
          x,
          y,
          vx: Math.cos(ang) * spd,
          vy: Math.sin(ang) * spd,
          life: 0.28,
          maxLife: 0.28,
          color,
        });
      }
    };

    const resetSim = () => {
      sim.screen = "title";
      sim.menuCursor = 0;
      sim.paused = false;
      sim.pauseCursor = 0;
      sim.px = 213;
      sim.py = 138;
      sim.fx = 1;
      sim.fy = 0;
      sim.hp = 100;
      sim.ki = 100;
      sim.ssj = false;
      sim.techIdx = 0;
      sim.punchTimer = 0;
      sim.score = 0;
      sim.projectiles = [];
      sim.sparks = [];
    };

    const draw = (now: number) => {
      const dt = Math.min(0.05, Math.max(0.001, (now - lastTime) * 0.001));
      lastTime = now;
      sim.tick += 1;

      if (localResetCounter !== resetSignalRef.current) {
        localResetCounter = resetSignalRef.current;
        resetSim();
      }

      fpsAccum += dt;
      fpsFrames += 1;
      if (fpsAccum >= 0.4) {
        setFpsDisplay(Math.round(fpsFrames / fpsAccum));
        fpsAccum = 0;
        fpsFrames = 0;
      }

      const bits = previewActive
        ? keyBitsRef.current | touchBitsRef.current | pollGamepadBits()
        : 0;
      const justPressed = bits & ~prevBits;
      if (sim.tick % 4 === 0 || bits !== prevBits) {
        setInputDisplayBits(bits);
      }
      prevBits = bits;

      const w = canvas.width;
      const h = canvas.height;

      // 1. Update simulation when preview shell is active
      if (previewActive && rom?.valid) {
        if (sim.screen === "title") {
          if (justPressed & BTN_UP) sim.menuCursor = (sim.menuCursor + 2) % 3;
          if (justPressed & BTN_DOWN) sim.menuCursor = (sim.menuCursor + 1) % 3;
          if (justPressed & (BTN_A | BTN_START)) {
            if (sim.menuCursor === 0 || sim.menuCursor === 1) {
              sim.screen = "arena";
              sim.paused = false;
              sim.techIdx = sim.menuCursor === 1 ? 1 : 0;
              spawnSparks(sim.px, sim.py, "#fbbf24", 12);
            } else {
              sim.screen = "controls";
            }
          }
        } else if (sim.screen === "controls") {
          if (justPressed & (BTN_B | BTN_START | BTN_A)) {
            sim.screen = "title";
          }
        } else if (sim.screen === "arena") {
          if (justPressed & BTN_START) {
            sim.paused = !sim.paused;
            sim.pauseCursor = 0;
          }
          if (sim.paused) {
            if (justPressed & (BTN_UP | BTN_DOWN)) sim.pauseCursor = 1 - sim.pauseCursor;
            if (justPressed & BTN_B) sim.paused = false;
            if (justPressed & BTN_A) {
              if (sim.pauseCursor === 0) sim.paused = false;
              else {
                sim.paused = false;
                sim.screen = "title";
              }
            }
          } else {
            // Movement (8 directions)
            let mx = 0;
            let my = 0;
            if (bits & BTN_LEFT) mx -= 1;
            if (bits & BTN_RIGHT) mx += 1;
            if (bits & BTN_UP) my -= 1;
            if (bits & BTN_DOWN) my += 1;
            if (mx !== 0 || my !== 0) {
              const len = Math.hypot(mx, my);
              sim.fx = mx / len;
              sim.fy = my / len;
              const speed = (bits & BTN_R ? 155 : 108) * (sim.ssj ? 1.35 : 1);
              sim.px = Math.max(24, Math.min(w - 24, sim.px + sim.fx * speed * dt));
              sim.py = Math.max(54, Math.min(h - 24, sim.py + sim.fy * speed * dt));
            }

            // Cycle Techniques (L / R)
            if (justPressed & BTN_L) {
              sim.techIdx = (sim.techIdx + TECHNIQUES.length - 1) % TECHNIQUES.length;
            }
            if (justPressed & BTN_R && mx === 0 && my === 0) {
              sim.techIdx = (sim.techIdx + 1) % TECHNIQUES.length;
            }

            // Select toggles Super Saiyan transformation
            if (justPressed & BTN_SELECT) {
              sim.ssj = !sim.ssj;
              spawnSparks(sim.px, sim.py, sim.ssj ? "#fde047" : "#38bdf8", 14);
            }

            // A: Melee Strike
            if (justPressed & BTN_A) {
              sim.punchTimer = 0.16;
              spawnSparks(sim.px + sim.fx * 16, sim.py + sim.fy * 16, "#f8fafc", 8);
            }

            // B: Fire Active Technique
            if (justPressed & BTN_B) {
              const tech = TECHNIQUES[sim.techIdx];
              if (sim.ki >= tech.cost) {
                sim.ki -= tech.cost;
                sim.projectiles.push({
                  x: sim.px + sim.fx * 12,
                  y: sim.py + sim.fy * 12 - 2,
                  vx: sim.fx * tech.speed,
                  vy: sim.fy * tech.speed,
                  life: 1.35,
                  color: tech.color,
                  radius: tech.radius,
                  beam: tech.beam,
                });
                spawnSparks(sim.px + sim.fx * 10, sim.py + sim.fy * 10, tech.color, 6);
              }
            }

            // Ki regen / SSJ drain balance
            const regenRate = sim.ssj ? 8 : 16;
            sim.ki = Math.min(100, sim.ki + regenRate * dt);
            if (sim.punchTimer > 0) sim.punchTimer = Math.max(0, sim.punchTimer - dt);

            // Projectiles & orb pickups
            sim.projectiles = sim.projectiles.filter((p) => {
              p.x += p.vx * dt;
              p.y += p.vy * dt;
              p.life -= dt;
              return p.life > 0 && p.x > -20 && p.x < w + 20 && p.y > 20 && p.y < h + 20;
            });

            for (const orb of sim.orbs) {
              orb.phase += dt * 3;
              const hitPlayer = Math.hypot(orb.x - sim.px, orb.y - sim.py) < 16;
              const hitProj = sim.projectiles.some(
                (p) => Math.hypot(p.x - orb.x, p.y - orb.y) < p.radius + 7
              );
              if (hitPlayer || hitProj) {
                sim.score += 250;
                sim.ki = Math.min(100, sim.ki + 22);
                spawnSparks(orb.x, orb.y, "#34d399", 10);
                orb.x = 40 + ((sim.tick * 73 + Math.round(orb.y * 11)) % (w - 80));
                orb.y = 66 + ((sim.tick * 41 + Math.round(orb.x * 7)) % (h - 96));
              }
            }
          }
        }
      }

      sim.sparks = sim.sparks.filter((s) => {
        s.x += s.vx * dt;
        s.y += s.vy * dt;
        s.life -= dt;
        return s.life > 0;
      });

      // 2. Render 426x240 16:9 Canvas
      const grad = ctx.createLinearGradient(0, 0, 0, h);
      grad.addColorStop(0, "#091230");
      grad.addColorStop(0.55, "#152352");
      grad.addColorStop(1, "#050914");
      ctx.fillStyle = grad;
      ctx.fillRect(0, 0, w, h);

      // Idle / Waiting Screen before clicking "Start Game Preview (60 FPS)"
      if (!previewActive || !rom?.valid) {
        if (rom?.valid && introCanvasRef.current) {
          ctx.save();
          ctx.globalAlpha = 0.42;
          ctx.drawImage(introCanvasRef.current, 53, 0, 320, 213);
          ctx.restore();
        }
        const t = now * 0.001;
        for (let i = 0; i < 6; i++) {
          const y = h * 0.56 + Math.sin(t * 2.2 + i) * 12 + i * 9;
          ctx.fillStyle = rom?.valid
            ? `rgba(251, 191, 36, ${0.09 + i * 0.02})`
            : `rgba(56, 189, 248, ${0.06 + i * 0.015})`;
          ctx.fillRect(0, y, w, 3);
        }

        ctx.textAlign = "center";
        ctx.fillStyle = rom?.valid ? "#fbbf24" : "#94a3b8";
        ctx.font = "bold 18px monospace";
        ctx.fillText(
          rom?.valid ? "DBZBUUSFURY VERIFIED IN BROWSER" : "DROP US dbz.gba TO BOOT",
          w / 2,
          h / 2 - 18
        );
        ctx.fillStyle = "#e2e8f0";
        ctx.font = "11px monospace";
        ctx.fillText(
          rom?.valid
            ? `${rom.title} (${rom.code}) - 426x240 16:9 HD - WASM Shell Ready`
            : "100% Client-Side BYOR Validation & Android OBB Packer",
          w / 2,
          h / 2 + 6
        );
        ctx.fillStyle = rom?.valid ? "#34d399" : "#64748b";
        ctx.font = "10px monospace";
        ctx.fillText(
          rom?.valid
            ? "CLICK 'START GAME PREVIEW (60 FPS)' OR 'PACK & DOWNLOAD ANDROID .OBB'"
            : "Zero server uploads - SHA-1 & CRC-32 computed locally",
          w / 2,
          h / 2 + 28
        );
        raf = requestAnimationFrame(draw);
        return;
      }

      // Active Preview: Title Screen
      if (sim.screen === "title") {
        if (introCanvasRef.current) {
          ctx.drawImage(introCanvasRef.current, 53, 8, 320, 213);
          ctx.fillStyle = "rgba(5, 9, 24, 0.55)";
          ctx.fillRect(0, 0, w, h);
        } else {
          // Starfield & Ki horizon
          for (let i = 0; i < 24; i++) {
            const sx = (i * 59 + Math.floor(sim.tick * 0.35)) % w;
            const sy = 22 + ((i * 37) % 100);
            ctx.fillStyle = i % 3 === 0 ? "#fde047" : "#93c5fd";
            ctx.fillRect(sx, sy, 2, 2);
          }
          ctx.fillStyle = "rgba(251, 191, 36, 0.16)";
          ctx.fillRect(0, 128, w, 2);
          ctx.fillRect(0, 134, w, 1);
        }

        // Gold header bars
        ctx.fillStyle = "#f59e0b";
        ctx.fillRect(0, 0, w, 3);
        ctx.fillRect(0, h - 3, w, 3);

        ctx.textAlign = "center";
        ctx.fillStyle = "#fbbf24";
        ctx.font = "bold 20px monospace";
        ctx.fillText("DRAGON BALL Z: BUU'S FURY", w / 2, 46);

        ctx.fillStyle = "#38bdf8";
        ctx.font = "bold 11px monospace";
        ctx.fillText("LOGMMO WASM RUNTIME SHELL (60 FPS)", w / 2, 66);

        const items = ["START PLAYABLE DEMO", "TECHNIQUE TEST ARENA", "CONTROLS & HOT-SWAP"];
        items.forEach((label, idx) => {
          const y = 112 + idx * 24;
          const active = sim.menuCursor === idx;
          if (active) {
            ctx.fillStyle = "rgba(251, 191, 36, 0.18)";
            ctx.fillRect(w / 2 - 112, y - 14, 224, 19);
            ctx.strokeStyle = "#fbbf24";
            ctx.lineWidth = 1;
            ctx.strokeRect(w / 2 - 112, y - 14, 224, 19);
          }
          ctx.fillStyle = active ? "#fde047" : "#cbd5e1";
          ctx.font = active ? "bold 12px monospace" : "12px monospace";
          ctx.fillText(active ? `> ${label} <` : label, w / 2, y);
        });

        ctx.fillStyle = "#34d399";
        ctx.font = "10px monospace";
        ctx.fillText("READY FOR buus-engine HOT-SWAP - PRESS A / ENTER", w / 2, h - 16);
      } else if (sim.screen === "controls") {
        ctx.fillStyle = "rgba(10, 16, 40, 0.94)";
        ctx.fillRect(18, 16, w - 36, h - 32);
        ctx.strokeStyle = "#f59e0b";
        ctx.strokeRect(18, 16, w - 36, h - 32);

        ctx.textAlign = "center";
        ctx.fillStyle = "#fbbf24";
        ctx.font = "bold 14px monospace";
        ctx.fillText("WASM RUNTIME SHELL & CONTROLS", w / 2, 40);

        ctx.textAlign = "left";
        ctx.font = "11px monospace";
        const rows = [
          ["MOVE", "Arrows / WASD / Left Stick / D-Pad"],
          ["ATTACK / CONFIRM (A)", "Z / J / Space / Gamepad South / Touch A"],
          ["KI BLAST (B)", "X / K / Gamepad East / Touch B"],
          ["CYCLE TECH (L / R)", "Q / E / LB / RB / Touch L & R"],
          ["SUPER SAIYAN (SELECT)", "Tab / C / Gamepad Select"],
          ["PAUSE (START)", "Enter / Esc / Gamepad Start"],
        ];
        rows.forEach(([k, v], i) => {
          const y = 66 + i * 21;
          ctx.fillStyle = "#fbbf24";
          ctx.fillText(k, 34, y);
          ctx.fillStyle = "#e2e8f0";
          ctx.fillText(v, 182, y);
        });

        ctx.textAlign = "center";
        ctx.fillStyle = "#34d399";
        ctx.font = "10px monospace";
        ctx.fillText(
          `ROM: ${rom.title} (${rom.code}) - buus-engine HOT-SWAP TARGET READY`,
          w / 2,
          h - 38
        );
        ctx.fillStyle = "#94a3b8";
        ctx.fillText("PRESS B / START / TAP TO RETURN", w / 2, h - 22);
      } else {
        // Active Playable 60 FPS Ki Arena Shell
        // Arena floor perspective grid
        ctx.fillStyle = "#0b1a2e";
        ctx.fillRect(0, 48, w, h - 48);
        ctx.strokeStyle = "rgba(56, 189, 248, 0.12)";
        ctx.lineWidth = 1;
        for (let gx = 0; gx <= w; gx += 32) {
          ctx.beginPath();
          ctx.moveTo(gx, 48);
          ctx.lineTo(gx, h);
          ctx.stroke();
        }
        for (let gy = 48; gy <= h; gy += 24) {
          ctx.beginPath();
          ctx.moveTo(0, gy);
          ctx.lineTo(w, gy);
          ctx.stroke();
        }
        // Arena border
        ctx.strokeStyle = "rgba(251, 191, 36, 0.35)";
        ctx.strokeRect(12, 48, w - 24, h - 62);

        // Collectible Ki Orbs
        for (const orb of sim.orbs) {
          const bob = Math.sin(orb.phase) * 2.5;
          ctx.fillStyle = "rgba(52, 211, 153, 0.25)";
          ctx.beginPath();
          ctx.arc(orb.x, orb.y + bob, 8, 0, Math.PI * 2);
          ctx.fill();
          ctx.fillStyle = "#34d399";
          ctx.beginPath();
          ctx.arc(orb.x, orb.y + bob, 4, 0, Math.PI * 2);
          ctx.fill();
        }

        // Z-Fighter Aura & Pixel Sprite
        const auraR = sim.ssj ? 17 + Math.sin(sim.tick * 0.45) * 3 : 12;
        ctx.fillStyle = sim.ssj ? "rgba(250, 204, 21, 0.28)" : "rgba(56, 189, 248, 0.16)";
        ctx.beginPath();
        ctx.arc(sim.px, sim.py, auraR, 0, Math.PI * 2);
        ctx.fill();

        // Shadow
        ctx.fillStyle = "rgba(0, 0, 0, 0.45)";
        ctx.beginPath();
        ctx.ellipse(sim.px, sim.py + 10, 9, 4, 0, 0, Math.PI * 2);
        ctx.fill();

        // Orange Gi body
        ctx.fillStyle = "#ea580c";
        ctx.fillRect(Math.round(sim.px - 6), Math.round(sim.py - 4), 12, 11);
        // Blue belt/undershirt
        ctx.fillStyle = "#1d4ed8";
        ctx.fillRect(Math.round(sim.px - 6), Math.round(sim.py + 1), 12, 3);
        // Head
        ctx.fillStyle = "#fed7aa";
        ctx.fillRect(Math.round(sim.px - 5), Math.round(sim.py - 12), 10, 8);
        // Hair (Black -> Gold in SSJ)
        ctx.fillStyle = sim.ssj ? "#fde047" : "#0f172a";
        ctx.fillRect(Math.round(sim.px - 6), Math.round(sim.py - 16), 12, 5);
        ctx.fillRect(Math.round(sim.px - 4), Math.round(sim.py - 19), 8, 3);
        // Eyes facing direction
        ctx.fillStyle = sim.ssj ? "#22d3ee" : "#0f172a";
        const ex = Math.round(sim.px + sim.fx * 2);
        ctx.fillRect(ex - 2, Math.round(sim.py - 9), 2, 2);
        ctx.fillRect(ex + 1, Math.round(sim.py - 9), 2, 2);

        // Melee punch shockwave arc
        if (sim.punchTimer > 0) {
          ctx.strokeStyle = "#f8fafc";
          ctx.lineWidth = 2;
          ctx.beginPath();
          ctx.arc(
            sim.px + sim.fx * 14,
            sim.py + sim.fy * 14,
            8 + (0.16 - sim.punchTimer) * 40,
            0,
            Math.PI * 2
          );
          ctx.stroke();
        }

        // Ki Projectiles / Beams
        for (const p of sim.projectiles) {
          ctx.fillStyle = p.color;
          if (p.beam) {
            ctx.fillRect(
              Math.round(p.x - p.radius),
              Math.round(p.y - p.radius * 0.65),
              p.radius * 2 + 8,
              Math.round(p.radius * 1.3)
            );
            ctx.fillStyle = "#ffffff";
            ctx.fillRect(Math.round(p.x - 3), Math.round(p.y - 2), 8, 4);
          } else {
            ctx.beginPath();
            ctx.arc(p.x, p.y, p.radius, 0, Math.PI * 2);
            ctx.fill();
            ctx.fillStyle = "#ffffff";
            ctx.beginPath();
            ctx.arc(p.x, p.y, Math.max(2, p.radius * 0.45), 0, Math.PI * 2);
            ctx.fill();
          }
        }

        // Sparks
        for (const s of sim.sparks) {
          ctx.globalAlpha = Math.max(0, s.life / s.maxLife);
          ctx.fillStyle = s.color;
          ctx.fillRect(Math.round(s.x - 1), Math.round(s.y - 1), 3, 3);
        }
        ctx.globalAlpha = 1;

        // Top 16:9 Retina HUD Strip
        ctx.fillStyle = "rgba(6, 10, 24, 0.88)";
        ctx.fillRect(0, 0, w, 34);
        ctx.fillStyle = "#f59e0b";
        ctx.fillRect(0, 33, w, 1);

        // HP & Ki gauges
        ctx.textAlign = "left";
        ctx.font = "bold 9px monospace";
        ctx.fillStyle = "#fca5a5";
        ctx.fillText("HP", 10, 13);
        ctx.fillStyle = "#1e293b";
        ctx.fillRect(26, 6, 76, 7);
        ctx.fillStyle = "#ef4444";
        ctx.fillRect(26, 6, Math.round(76 * (sim.hp / 100)), 7);

        ctx.fillStyle = "#7dd3fc";
        ctx.fillText("KI", 10, 26);
        ctx.fillStyle = "#1e293b";
        ctx.fillRect(26, 19, 76, 7);
        ctx.fillStyle = sim.ssj ? "#facc15" : "#38bdf8";
        ctx.fillRect(26, 19, Math.round(76 * (sim.ki / 100)), 7);

        // Active Technique & SSJ pill
        const activeTech = TECHNIQUES[sim.techIdx];
        ctx.fillStyle = "#0f172a";
        ctx.fillRect(112, 6, 134, 21);
        ctx.strokeStyle = activeTech.color;
        ctx.strokeRect(112, 6, 134, 21);
        ctx.fillStyle = activeTech.color;
        ctx.font = "bold 9px monospace";
        ctx.fillText(activeTech.name, 118, 19);

        // Power Level & WASM Shell FPS readout
        const pl = (sim.ssj ? 450000 : 9001) + sim.score;
        ctx.textAlign = "right";
        ctx.fillStyle = sim.ssj ? "#fde047" : "#34d399";
        ctx.font = "bold 10px monospace";
        ctx.fillText(`PL ${pl.toLocaleString()}${sim.ssj ? " [SSJ]" : ""}`, w - 10, 14);
        ctx.fillStyle = "#94a3b8";
        ctx.font = "9px monospace";
        ctx.fillText(`WASM SHELL • ${fpsDisplay} FPS`, w - 10, 27);

        // Bottom Shell Hot-Swap Readiness Strip
        ctx.fillStyle = "rgba(6, 10, 24, 0.78)";
        ctx.fillRect(0, h - 14, w, 14);
        ctx.textAlign = "left";
        ctx.fillStyle = "#34d399";
        ctx.font = "9px monospace";
        ctx.fillText("WASM RUNTIME SHELL READY FOR buus-engine HOT-SWAP", 8, h - 4);
        ctx.textAlign = "right";
        ctx.fillStyle = "#fbbf24";
        ctx.fillText("L/R:TECH  SELECT:SSJ  START:PAUSE", w - 8, h - 4);

        // Pause Overlay
        if (sim.paused) {
          ctx.fillStyle = "rgba(4, 7, 18, 0.82)";
          ctx.fillRect(68, 48, w - 136, h - 80);
          ctx.strokeStyle = "#fbbf24";
          ctx.strokeRect(68, 48, w - 136, h - 80);

          ctx.textAlign = "center";
          ctx.fillStyle = "#fbbf24";
          ctx.font = "bold 14px monospace";
          ctx.fillText("PAUSED - WASM RUNTIME SHELL", w / 2, 74);

          ctx.fillStyle = "#94a3b8";
          ctx.font = "10px monospace";
          ctx.fillText(`ROM: ${rom.title} (${rom.code}) • INPUT 0x${bits.toString(16).padStart(4, "0")}`, w / 2, 94);
          ctx.fillText("Engine Slot: ready for buus-engine core", w / 2, 109);

          ["RESUME PREVIEW", "RETURN TO TITLE"].forEach((lbl, idx) => {
            const y = 138 + idx * 24;
            const sel = sim.pauseCursor === idx;
            ctx.fillStyle = sel ? "#fde047" : "#cbd5e1";
            ctx.font = sel ? "bold 12px monospace" : "12px monospace";
            ctx.fillText(sel ? `> ${lbl} <` : lbl, w / 2, y);
          });
        }
      }

      raf = requestAnimationFrame(draw);
    };

    raf = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(raf);
  }, [previewActive, rom, fpsDisplay]);

  const setPointerButton = (pointerId: number, bit: number | null) => {
    if (bit === null) {
      touchMapRef.current.delete(pointerId);
    } else {
      touchMapRef.current.set(pointerId, bit);
    }
    let combined = 0;
    for (const b of touchMapRef.current.values()) combined |= b;
    touchBitsRef.current = combined;
  };

  const makeTouchProps = (bit: number) => ({
    onPointerDown: (e: React.PointerEvent) => {
      e.preventDefault();
      e.currentTarget.setPointerCapture?.(e.pointerId);
      setPointerButton(e.pointerId, bit);
    },
    onPointerUp: (e: React.PointerEvent) => {
      e.preventDefault();
      setPointerButton(e.pointerId, null);
    },
    onPointerCancel: (e: React.PointerEvent) => {
      setPointerButton(e.pointerId, null);
    },
    onLostPointerCapture: (e: React.PointerEvent) => {
      setPointerButton(e.pointerId, null);
    },
  });

  const toggleFullscreen = () => {
    const el = containerRef.current;
    if (!el) return;
    if (document.fullscreenElement) {
      document.exitFullscreen().catch(() => {});
    } else {
      el.requestFullscreen?.().catch(() => {});
    }
  };

  return (
    <section
      ref={containerRef}
      className="overflow-hidden rounded-2xl border border-amber-400/35 bg-slate-950 shadow-2xl"
    >
      {/* Viewport Status & Toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-slate-800 bg-slate-900/90 px-4 py-2.5 text-xs">
        <div className="flex flex-wrap items-center gap-2 font-mono text-slate-300">
          <Gamepad2 className="h-4 w-4 text-amber-400" />
          <span>
            {gamepadName ? `Gamepad: ${gamepadName.slice(0, 24)}` : "Keyboard + Gamepad + Touch"}
          </span>
          {previewActive && (
            <span className="inline-flex items-center gap-1 rounded-md border border-emerald-400/40 bg-emerald-400/10 px-2 py-0.5 text-[11px] font-bold text-emerald-300">
              <Cpu className="h-3 w-3" /> {fpsDisplay} FPS • WASM Runtime Shell
            </span>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {previewActive && (
            <button
              type="button"
              onClick={() => {
                resetSignalRef.current += 1;
              }}
              className="inline-flex items-center gap-1 rounded-lg border border-slate-700 bg-slate-800 px-2.5 py-1 font-bold text-slate-200 hover:border-amber-400/50"
            >
              <RotateCcw className="h-3.5 w-3.5" /> Reset
            </button>
          )}
          <button
            type="button"
            onClick={() => setShowTouchPad((v) => !v)}
            className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1 font-bold ${
              showTouchPad
                ? "bg-amber-400 text-slate-950"
                : "border border-slate-700 bg-slate-800 text-slate-300 hover:border-amber-400/50"
            }`}
          >
            <Smartphone className="h-3.5 w-3.5" /> Touch Pad
          </button>
          <button
            type="button"
            onClick={onToggleScanlines}
            className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1 font-bold ${
              scanlines
                ? "bg-emerald-400 text-slate-950"
                : "border border-slate-700 bg-slate-800 text-slate-300 hover:border-amber-400/50"
            }`}
          >
            <Monitor className="h-3.5 w-3.5" /> GBA LCD
          </button>
          <button
            type="button"
            onClick={toggleFullscreen}
            className="inline-flex items-center gap-1 rounded-lg border border-slate-700 bg-slate-800 px-2.5 py-1 font-bold text-slate-200 hover:border-amber-400/50"
          >
            <Maximize2 className="h-3.5 w-3.5" /> Fullscreen
          </button>
        </div>
      </div>

      {/* 16:9 426x240 HD Canvas */}
      <div className="relative aspect-[16/9] w-full bg-black">
        <canvas
          ref={canvasRef}
          width={426}
          height={240}
          tabIndex={0}
          className="h-full w-full outline-none"
          style={{ imageRendering: "pixelated" }}
        />

        {scanlines && (
          <div
            className="pointer-events-none absolute inset-0 opacity-30"
            style={{
              backgroundImage:
                "repeating-linear-gradient(0deg, rgba(0,0,0,0.65) 0px, rgba(0,0,0,0.65) 2px, transparent 2px, transparent 4px)",
            }}
          />
        )}

        {/* Quick Launch Action Overlay when ROM is verified & preview hasn't booted yet */}
        {rom?.valid && !previewActive && (
          <div className="absolute inset-x-0 bottom-3 flex flex-wrap items-center justify-center gap-2.5 px-3 sm:bottom-5">
            <button
              type="button"
              onClick={onStartPreview}
              className="inline-flex min-h-[42px] items-center gap-2 rounded-xl bg-gradient-to-b from-amber-400 to-amber-600 px-4 py-2 text-xs font-extrabold text-slate-950 shadow-lg shadow-amber-500/25 transition hover:brightness-110 sm:text-sm"
            >
              <Play className="h-4 w-4 fill-current" />
              Start Game Preview (60 FPS)
            </button>
            <button
              type="button"
              disabled={packingObb}
              onClick={onPackObb}
              className="inline-flex min-h-[42px] items-center gap-2 rounded-xl border border-emerald-400/60 bg-slate-950/90 px-4 py-2 text-xs font-extrabold text-emerald-300 shadow-lg backdrop-blur transition hover:bg-emerald-500/20 disabled:opacity-60 sm:text-sm"
            >
              <Package className="h-4 w-4" />
              {packingObb ? "Packing Stored-ZIP OBB..." : "Pack & Download Android .obb"}
            </button>
          </div>
        )}
      </div>

      {/* Interactive Virtual GBA Touch Controls */}
      {showTouchPad && (
        <div className="select-none border-t border-slate-800 bg-slate-900/95 px-4 py-4 touch-none">
          <div className="mx-auto flex max-w-3xl flex-wrap items-center justify-between gap-4">
            {/* Left: L shoulder + Cross D-Pad */}
            <div className="flex flex-col items-center gap-2">
              <button
                type="button"
                {...makeTouchProps(BTN_L)}
                className="w-20 rounded-lg border border-slate-700 bg-slate-800 py-1.5 text-xs font-bold text-slate-200 active:bg-amber-400 active:text-slate-950"
              >
                L (Tech)
              </button>
              <div className="grid grid-cols-3 gap-1.5">
                <div />
                <button
                  type="button"
                  aria-label="D-Pad Up"
                  {...makeTouchProps(BTN_UP)}
                  className="flex h-11 w-11 items-center justify-center rounded-lg border border-slate-700 bg-slate-800 text-sm font-black text-white active:bg-amber-400 active:text-slate-950"
                >
                  ^
                </button>
                <div />
                <button
                  type="button"
                  aria-label="D-Pad Left"
                  {...makeTouchProps(BTN_LEFT)}
                  className="flex h-11 w-11 items-center justify-center rounded-lg border border-slate-700 bg-slate-800 text-sm font-black text-white active:bg-amber-400 active:text-slate-950"
                >
                  &lt;
                </button>
                <div className="flex h-11 w-11 items-center justify-center rounded-lg bg-slate-950/70 text-[10px] font-mono text-slate-500">
                  PAD
                </div>
                <button
                  type="button"
                  aria-label="D-Pad Right"
                  {...makeTouchProps(BTN_RIGHT)}
                  className="flex h-11 w-11 items-center justify-center rounded-lg border border-slate-700 bg-slate-800 text-sm font-black text-white active:bg-amber-400 active:text-slate-950"
                >
                  &gt;
                </button>
                <div />
                <button
                  type="button"
                  aria-label="D-Pad Down"
                  {...makeTouchProps(BTN_DOWN)}
                  className="flex h-11 w-11 items-center justify-center rounded-lg border border-slate-700 bg-slate-800 text-sm font-black text-white active:bg-amber-400 active:text-slate-950"
                >
                  v
                </button>
                <div />
              </div>
            </div>

            {/* Center: Select / Start + Input State */}
            <div className="flex flex-col items-center gap-2">
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  {...makeTouchProps(BTN_SELECT)}
                  className="rounded-full border border-slate-700 bg-slate-800 px-3.5 py-1.5 text-[11px] font-bold uppercase text-amber-300 active:bg-amber-400 active:text-slate-950"
                >
                  Select (SSJ)
                </button>
                <button
                  type="button"
                  {...makeTouchProps(BTN_START)}
                  className="rounded-full border border-slate-700 bg-slate-800 px-3.5 py-1.5 text-[11px] font-bold uppercase text-emerald-300 active:bg-emerald-400 active:text-slate-950"
                >
                  Start
                </button>
              </div>
              <div className="font-mono text-[10px] text-slate-400">
                INPUT: 0x{inputDisplayBits.toString(16).padStart(4, "0")}
              </div>
            </div>

            {/* Right: R shoulder + B / A Buttons */}
            <div className="flex flex-col items-center gap-2">
              <button
                type="button"
                {...makeTouchProps(BTN_R)}
                className="w-20 rounded-lg border border-slate-700 bg-slate-800 py-1.5 text-xs font-bold text-slate-200 active:bg-amber-400 active:text-slate-950"
              >
                R (Sprint)
              </button>
              <div className="flex items-center gap-3 pt-2">
                <button
                  type="button"
                  {...makeTouchProps(BTN_B)}
                  className="flex h-14 w-14 flex-col items-center justify-center rounded-full border-2 border-cyan-400/60 bg-cyan-500/20 text-sm font-black text-cyan-200 active:bg-cyan-400 active:text-slate-950"
                >
                  <span>B</span>
                  <span className="text-[9px] font-semibold">KI</span>
                </button>
                <button
                  type="button"
                  {...makeTouchProps(BTN_A)}
                  className="-mt-4 flex h-14 w-14 flex-col items-center justify-center rounded-full border-2 border-amber-400/70 bg-amber-500/20 text-sm font-black text-amber-200 active:bg-amber-400 active:text-slate-950"
                >
                  <span>A</span>
                  <span className="text-[9px] font-semibold">ATK</span>
                </button>
              </div>
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
