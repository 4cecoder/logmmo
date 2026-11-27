"use client";

import { useEffect, useRef, useState } from "react";

export type AuraTheme = "ssj" | "kamehameha" | "overdrive";

interface Props {
  theme: AuraTheme;
  onPowerLevelChange?: (power: number) => void;
}

const SIM_W = 192;
const SIM_H = 96;

const WGSL_SHADER = /* wgsl */ `
struct Params {
  res: vec2f,
  pointer: vec2f,
  vel: vec2f,
  time: f32,
  burst: f32,
  theme: u32,
  _pad: u32,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> velIn: array<vec2f>;
@group(0) @binding(2) var<storage, read_write> velOut: array<vec2f>;
@group(0) @binding(3) var<storage, read> dyeIn: array<vec4f>;
@group(0) @binding(4) var<storage, read_write> dyeOut: array<vec4f>;
@group(0) @binding(5) var<storage, read> pIn: array<f32>;
@group(0) @binding(6) var<storage, read_write> pOut: array<f32>;
@group(0) @binding(7) var<storage, read_write> divBuf: array<f32>;
@group(0) @binding(8) var<storage, read_write> curlBuf: array<f32>;

fn idx(x: i32, y: i32) -> u32 {
  let w = i32(params.res.x);
  let h = i32(params.res.y);
  let cx = clamp(x, 0, w - 1);
  let cy = clamp(y, 0, h - 1);
  return u32(cy * w + cx);
}

fn sampleVel(uv: vec2f) -> vec2f {
  let p = clamp(uv, vec2f(0.0), params.res - vec2f(1.001));
  let i0 = vec2i(floor(p));
  let f = fract(p);
  let v00 = velIn[idx(i0.x, i0.y)];
  let v10 = velIn[idx(i0.x + 1, i0.y)];
  let v01 = velIn[idx(i0.x, i0.y + 1)];
  let v11 = velIn[idx(i0.x + 1, i0.y + 1)];
  return mix(mix(v00, v10, f.x), mix(v01, v11, f.x), f.y);
}

fn sampleDye(uv: vec2f) -> vec4f {
  let p = clamp(uv, vec2f(0.0), params.res - vec2f(1.001));
  let i0 = vec2i(floor(p));
  let f = fract(p);
  let d00 = dyeIn[idx(i0.x, i0.y)];
  let d10 = dyeIn[idx(i0.x + 1, i0.y)];
  let d01 = dyeIn[idx(i0.x, i0.y + 1)];
  let d11 = dyeIn[idx(i0.x + 1, i0.y + 1)];
  return mix(mix(d00, d10, f.x), mix(d01, d11, f.x), f.y);
}

fn themeColor(t: f32) -> vec3f {
  if (params.theme == 1u) {
    return mix(vec3f(0.10, 0.65, 1.0), vec3f(0.75, 0.95, 1.0), t);
  }
  if (params.theme == 2u) {
    return mix(vec3f(1.0, 0.52, 0.05), vec3f(1.0, 0.96, 0.45), t);
  }
  return mix(vec3f(0.96, 0.62, 0.04), vec3f(0.22, 0.74, 0.97), t * 0.45);
}

@compute @workgroup_size(8, 8)
fn cs_advect_splat(@builtin(global_invocation_id) gid: vec3u) {
  let w = i32(params.res.x);
  let h = i32(params.res.y);
  let x = i32(gid.x);
  let y = i32(gid.y);
  if (x >= w || y >= h) { return; }

  let pos = vec2f(f32(x), f32(y));
  let id = idx(x, y);
  let prev = pos - velIn[id] * 0.85;
  var v = sampleVel(prev) * 0.985;
  var d = sampleDye(prev) * 0.972;

  // Ambient rising Super Saiyan Ki emitters along the bottom edge
  let waveX = (0.5 + 0.38 * sin(params.time * 1.1 + f32(x) * 0.05)) * params.res.x;
  let distAmb = length(pos - vec2f(waveX, params.res.y - 6.0));
  if (distAmb < 16.0) {
    let f = exp(-distAmb * distAmb / 65.0);
    v += vec2f(sin(params.time * 2.7 + f32(x) * 0.1) * 0.35, -1.65) * f;
    d += vec4f(themeColor(0.5 + 0.5 * sin(params.time + f32(x) * 0.08)) * 0.42 * f, f);
  }

  // Interactive cursor Ki wake + Kamehameha burst
  let ptr = params.pointer * params.res;
  let dp = pos - ptr;
  let dist = length(dp);
  let radius = select(11.0, 22.0, params.burst > 0.1);
  if (dist < radius * 2.0) {
    let splat = exp(-(dist * dist) / (radius * radius));
    let radial = normalize(dp + vec2f(0.0001)) * params.burst * 3.8;
    v += (params.vel * 2.4 + radial) * splat;
    let col = themeColor(fract(params.time * 0.25 + dist * 0.03));
    d += vec4f(col * (0.65 + params.burst * 1.2) * splat, splat);
  }

  // Buoyancy from Ki density
  v.y -= min(length(d.rgb), 1.5) * 0.14;

  velOut[id] = clamp(v, vec2f(-12.0), vec2f(12.0));
  dyeOut[id] = clamp(d, vec4f(0.0), vec4f(3.0));
}

@compute @workgroup_size(8, 8)
fn cs_curl_div(@builtin(global_invocation_id) gid: vec3u) {
  let w = i32(params.res.x);
  let h = i32(params.res.y);
  let x = i32(gid.x);
  let y = i32(gid.y);
  if (x >= w || y >= h) { return; }

  let vL = velIn[idx(x - 1, y)];
  let vR = velIn[idx(x + 1, y)];
  let vT = velIn[idx(x, y - 1)];
  let vB = velIn[idx(x, y + 1)];

  let id = idx(x, y);
  curlBuf[id] = 0.5 * ((vR.y - vL.y) - (vB.x - vT.x));
  divBuf[id] = 0.5 * ((vR.x - vL.x) + (vB.y - vT.y));
}

@compute @workgroup_size(8, 8)
fn cs_vorticity(@builtin(global_invocation_id) gid: vec3u) {
  let w = i32(params.res.x);
  let h = i32(params.res.y);
  let x = i32(gid.x);
  let y = i32(gid.y);
  if (x >= w || y >= h) { return; }

  let cL = abs(curlBuf[idx(x - 1, y)]);
  let cR = abs(curlBuf[idx(x + 1, y)]);
  let cT = abs(curlBuf[idx(x, y - 1)]);
  let cB = abs(curlBuf[idx(x, y + 1)]);
  let id = idx(x, y);
  let cC = curlBuf[id];

  var grad = vec2f(cR - cL, cB - cT);
  grad = grad / (length(grad) + 0.0001);
  let force = vec2f(grad.y, -grad.x) * cC * 0.45;
  velOut[id] = velIn[id] + force;
}

@compute @workgroup_size(8, 8)
fn cs_jacobi(@builtin(global_invocation_id) gid: vec3u) {
  let w = i32(params.res.x);
  let h = i32(params.res.y);
  let x = i32(gid.x);
  let y = i32(gid.y);
  if (x >= w || y >= h) { return; }

  let pL = pIn[idx(x - 1, y)];
  let pR = pIn[idx(x + 1, y)];
  let pT = pIn[idx(x, y - 1)];
  let pB = pIn[idx(x, y + 1)];
  let id = idx(x, y);
  pOut[id] = (pL + pR + pT + pB - divBuf[id]) * 0.25;
}

@compute @workgroup_size(8, 8)
fn cs_project(@builtin(global_invocation_id) gid: vec3u) {
  let w = i32(params.res.x);
  let h = i32(params.res.y);
  let x = i32(gid.x);
  let y = i32(gid.y);
  if (x >= w || y >= h) { return; }

  let pL = pIn[idx(x - 1, y)];
  let pR = pIn[idx(x + 1, y)];
  let pT = pIn[idx(x, y - 1)];
  let pB = pIn[idx(x, y + 1)];
  let id = idx(x, y);
  velOut[id] = velIn[id] - 0.5 * vec2f(pR - pL, pB - pT);
}

struct VsOut {
  @builtin(position) pos: vec4f,
  @location(0) uv: vec2f,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vi: u32) -> VsOut {
  var pts = array<vec2f, 3>(
    vec2f(-1.0, -1.0),
    vec2f(3.0, -1.0),
    vec2f(-1.0, 3.0)
  );
  var out: VsOut;
  let p = pts[vi];
  out.pos = vec4f(p, 0.0, 1.0);
  out.uv = vec2f(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return out;
}

@fragment
fn fs_display(@location(0) uv: vec2f) -> @location(0) vec4f {
  let d = sampleDye(uv * params.res);
  let energy = vec3f(1.0) - exp(-d.rgb * 1.45);
  let glow = pow(energy, vec3f(0.9));
  let alpha = clamp(length(glow) * 0.88, 0.0, 0.92);
  return vec4f(glow, alpha);
}
`;

export function KiFluidCanvas({ theme, onPowerLevelChange }: Props) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const themeRef = useRef<AuraTheme>(theme);
  const [backend, setBackend] = useState<"webgpu" | "canvas2d">("canvas2d");

  useEffect(() => {
    themeRef.current = theme;
  }, [theme]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;

    let cancelled = false;
    let rafId = 0;

    const ptr = { x: 0.5, y: 0.55, vx: 0, vy: 0, burst: 0 };
    const onMove = (e: PointerEvent) => {
      const rect = canvas.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      const nx = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
      const ny = Math.min(1, Math.max(0, (e.clientY - rect.top) / rect.height));
      ptr.vx = (nx - ptr.x) * 45;
      ptr.vy = (ny - ptr.y) * 45;
      ptr.x = nx;
      ptr.y = ny;
      const speed = Math.hypot(ptr.vx, ptr.vy);
      onPowerLevelChange?.(Math.min(999999, Math.round(9001 + speed * 4200)));
    };
    const onDown = () => {
      ptr.burst = 1.0;
      onPowerLevelChange?.(900100);
    };

    window.addEventListener("pointermove", onMove, { passive: true });
    window.addEventListener("pointerdown", onDown, { passive: true });

    const startCanvas2DFallback = () => {
      setBackend("canvas2d");
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      const particles = Array.from({ length: 68 }, (_, i) => ({
        x: ((i * 73) % 100) / 100,
        y: ((i * 37) % 100) / 100,
        vx: (Math.random() - 0.5) * 0.002,
        vy: -0.002 - Math.random() * 0.004,
        r: 18 + Math.random() * 44,
      }));
      const resize = () => {
        canvas.width = canvas.clientWidth || 960;
        canvas.height = canvas.clientHeight || 480;
      };
      resize();
      window.addEventListener("resize", resize);

      const loop = () => {
        if (cancelled) return;
        ctx.clearRect(0, 0, canvas.width, canvas.height);
        ctx.globalCompositeOperation = "lighter";
        for (const p of particles) {
          const dx = p.x - ptr.x;
          const dy = p.y - ptr.y;
          const d = Math.hypot(dx, dy) + 0.01;
          if (d < 0.28) {
            p.vx += ptr.vx * 0.00025 + (dx / d) * ptr.burst * 0.008;
            p.vy += ptr.vy * 0.00025 + (dy / d) * ptr.burst * 0.008;
          }
          p.x += p.vx;
          p.y += p.vy;
          p.vx *= 0.96;
          p.vy = p.vy * 0.97 - 0.00018;
          if (p.y < -0.15) {
            p.y = 1.12;
            p.x = Math.random();
          }
          if (p.x < -0.1) p.x = 1.1;
          if (p.x > 1.1) p.x = -0.1;

          const gx = p.x * canvas.width;
          const gy = p.y * canvas.height;
          const grad = ctx.createRadialGradient(gx, gy, 0, gx, gy, p.r * (1 + ptr.burst * 0.6));
          if (themeRef.current === "kamehameha") {
            grad.addColorStop(0, "rgba(125, 211, 252, 0.34)");
            grad.addColorStop(1, "rgba(14, 165, 233, 0)");
          } else if (themeRef.current === "overdrive") {
            grad.addColorStop(0, "rgba(253, 224, 71, 0.36)");
            grad.addColorStop(1, "rgba(249, 115, 22, 0)");
          } else {
            grad.addColorStop(0, "rgba(251, 191, 36, 0.32)");
            grad.addColorStop(1, "rgba(56, 189, 248, 0)");
          }
          ctx.fillStyle = grad;
          ctx.beginPath();
          ctx.arc(gx, gy, p.r * (1 + ptr.burst * 0.6), 0, Math.PI * 2);
          ctx.fill();
        }
        ptr.vx *= 0.85;
        ptr.vy *= 0.85;
        ptr.burst *= 0.88;
        rafId = requestAnimationFrame(loop);
      };
      rafId = requestAnimationFrame(loop);
      return () => window.removeEventListener("resize", resize);
    };

    const startWebGPU = async () => {
      const nav = navigator as Navigator & { gpu?: any };
      if (!nav.gpu) return startCanvas2DFallback();
      try {
        const adapter = await nav.gpu.requestAdapter();
        if (!adapter || cancelled) return startCanvas2DFallback();
        const device = await adapter.requestDevice();
        if (cancelled) return;
        const context = canvas.getContext("webgpu") as any;
        if (!context) return startCanvas2DFallback();

        const format = nav.gpu.getPreferredCanvasFormat();
        const syncSize = () => {
          const dpr = Math.min(window.devicePixelRatio || 1, 2);
          canvas.width = Math.max(320, Math.round((canvas.clientWidth || 960) * dpr));
          canvas.height = Math.max(180, Math.round((canvas.clientHeight || 480) * dpr));
        };
        syncSize();
        const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(syncSize) : null;
        ro?.observe(canvas);
        context.configure({ device, format, alphaMode: "premultiplied" });

        const module = device.createShaderModule({ code: WGSL_SHADER });
        const cells = SIM_W * SIM_H;
        const mkBuf = (bytes: number) =>
          device.createBuffer({
            size: bytes,
            usage: 0x0080 | 0x0008, // STORAGE | COPY_DST
          });

        const velA = mkBuf(cells * 8);
        const velB = mkBuf(cells * 8);
        const dyeA = mkBuf(cells * 16);
        const dyeB = mkBuf(cells * 16);
        const pA = mkBuf(cells * 4);
        const pB = mkBuf(cells * 4);
        const divBuf = mkBuf(cells * 4);
        const curlBuf = mkBuf(cells * 4);
        const uniformBuf = device.createBuffer({
          size: 48,
          usage: 0x0040 | 0x0008, // UNIFORM | COPY_DST
        });

        const bgl = device.createBindGroupLayout({
          entries: [
            { binding: 0, visibility: 7, buffer: { type: "uniform" } },
            { binding: 1, visibility: 6, buffer: { type: "read-only-storage" } },
            { binding: 2, visibility: 4, buffer: { type: "storage" } },
            { binding: 3, visibility: 6, buffer: { type: "read-only-storage" } },
            { binding: 4, visibility: 4, buffer: { type: "storage" } },
            { binding: 5, visibility: 6, buffer: { type: "read-only-storage" } },
            { binding: 6, visibility: 4, buffer: { type: "storage" } },
            { binding: 7, visibility: 4, buffer: { type: "storage" } },
            { binding: 8, visibility: 4, buffer: { type: "storage" } },
          ],
        });
        const layout = device.createPipelineLayout({ bindGroupLayouts: [bgl] });

        const mkCompute = (entryPoint: string) =>
          device.createComputePipeline({ layout, compute: { module, entryPoint } });
        const pipeAdvect = mkCompute("cs_advect_splat");
        const pipeCurlDiv = mkCompute("cs_curl_div");
        const pipeVort = mkCompute("cs_vorticity");
        const pipeJacobi = mkCompute("cs_jacobi");
        const pipeProject = mkCompute("cs_project");

        const pipeRender = device.createRenderPipeline({
          layout,
          vertex: { module, entryPoint: "vs_fullscreen" },
          fragment: {
            module,
            entryPoint: "fs_display",
            targets: [{ format }],
          },
          primitive: { topology: "triangle-list" },
        });

        const mkBG = (vIn: any, vOut: any, dIn: any, dOut: any, prIn: any, prOut: any) =>
          device.createBindGroup({
            layout: bgl,
            entries: [
              { binding: 0, resource: { buffer: uniformBuf } },
              { binding: 1, resource: { buffer: vIn } },
              { binding: 2, resource: { buffer: vOut } },
              { binding: 3, resource: { buffer: dIn } },
              { binding: 4, resource: { buffer: dOut } },
              { binding: 5, resource: { buffer: prIn } },
              { binding: 6, resource: { buffer: prOut } },
              { binding: 7, resource: { buffer: divBuf } },
              { binding: 8, resource: { buffer: curlBuf } },
            ],
          });

        const bgAdv = mkBG(velA, velB, dyeA, dyeB, pA, pB);
        const bgVort = mkBG(velB, velA, dyeB, dyeA, pA, pB);
        const bgCurl = mkBG(velA, velB, dyeB, dyeA, pA, pB);
        const bgJacAB = mkBG(velA, velB, dyeB, dyeA, pA, pB);
        const bgJacBA = mkBG(velA, velB, dyeB, dyeA, pB, pA);
        const bgProj = mkBG(velA, velB, dyeB, dyeA, pA, pB);
        const bgCopyBack = mkBG(velB, velA, dyeB, dyeA, pA, pB);

        setBackend("webgpu");
        const t0 = performance.now();
        const uData = new ArrayBuffer(48);
        const f32 = new Float32Array(uData);
        const u32 = new Uint32Array(uData);
        const wgX = Math.ceil(SIM_W / 8);
        const wgY = Math.ceil(SIM_H / 8);

        const frame = () => {
          if (cancelled) return;
          const t = (performance.now() - t0) * 0.001;
          f32[0] = SIM_W;
          f32[1] = SIM_H;
          f32[2] = ptr.x;
          f32[3] = ptr.y;
          f32[4] = ptr.vx;
          f32[5] = ptr.vy;
          f32[6] = t;
          f32[7] = ptr.burst;
          u32[8] = themeRef.current === "kamehameha" ? 1 : themeRef.current === "overdrive" ? 2 : 0;
          u32[9] = 0;
          device.queue.writeBuffer(uniformBuf, 0, uData);

          const enc = device.createCommandEncoder();
          const cp = enc.beginComputePass();
          cp.setPipeline(pipeAdvect);
          cp.setBindGroup(0, bgAdv);
          cp.dispatchWorkgroups(wgX, wgY);

          cp.setPipeline(pipeCurlDiv);
          cp.setBindGroup(0, bgVort);
          cp.dispatchWorkgroups(wgX, wgY);

          cp.setPipeline(pipeVort);
          cp.setBindGroup(0, bgVort);
          cp.dispatchWorkgroups(wgX, wgY);

          cp.setPipeline(pipeCurlDiv);
          cp.setBindGroup(0, bgCurl);
          cp.dispatchWorkgroups(wgX, wgY);

          cp.setPipeline(pipeJacobi);
          for (let i = 0; i < 6; i++) {
            cp.setBindGroup(0, bgJacAB);
            cp.dispatchWorkgroups(wgX, wgY);
            cp.setBindGroup(0, bgJacBA);
            cp.dispatchWorkgroups(wgX, wgY);
          }

          cp.setPipeline(pipeProject);
          cp.setBindGroup(0, bgProj);
          cp.dispatchWorkgroups(wgX, wgY);
          cp.end();

          // Swap velB -> velA and dyeB -> dyeA for next frame
          enc.copyBufferToBuffer(velB, 0, velA, 0, cells * 8);
          enc.copyBufferToBuffer(dyeB, 0, dyeA, 0, cells * 16);

          const rp = enc.beginRenderPass({
            colorAttachments: [
              {
                view: context.getCurrentTexture().createView(),
                clearValue: { r: 0, g: 0, b: 0, a: 0 },
                loadOp: "clear",
                storeOp: "store",
              },
            ],
          });
          rp.setPipeline(pipeRender);
          rp.setBindGroup(0, bgCopyBack);
          rp.draw(3);
          rp.end();

          device.queue.submit([enc.finish()]);
          ptr.vx *= 0.82;
          ptr.vy *= 0.82;
          ptr.burst *= 0.85;
          rafId = requestAnimationFrame(frame);
        };
        rafId = requestAnimationFrame(frame);
      } catch {
        startCanvas2DFallback();
      }
    };

    startWebGPU();

    return () => {
      cancelled = true;
      cancelAnimationFrame(rafId);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerdown", onDown);
    };
  }, [onPowerLevelChange]);

  return (
    <>
      <canvas
        ref={canvasRef}
        className="pointer-events-none absolute inset-0 h-full w-full opacity-80 mix-blend-screen"
      />
      <span className="pointer-events-none absolute bottom-3 right-3 rounded-full border border-amber-400/30 bg-slate-950/75 px-2.5 py-0.5 text-[10px] font-mono uppercase tracking-wider text-amber-300/90 backdrop-blur">
        {backend === "webgpu" ? "WebGPU Navier-Stokes Fluid" : "Ki Plasma Renderer"}
      </span>
    </>
  );
}
