export const EXPECTED_ROM_BYTES = 8 * 1024 * 1024;
export const EXPECTED_SHA1 = "f1c4b07554d2a3b1ad2f325307051e775ce68087";
export const OBB_VERSION_CODE = 10003;
export const OBB_APPLICATION_ID = "com.logmmo.client";
export const OBB_FILENAME = `main.${OBB_VERSION_CODE}.${OBB_APPLICATION_ID}.obb`;
export const WASM_PATH = "/logmmo/wasm/logmmo_wasm.wasm";

export interface RomInfo {
  name: string;
  size: number;
  title: string;
  code: string;
  sha1: string;
  valid: boolean;
  officialSha1Match: boolean;
  wasmValidated: boolean;
  introRgba: Uint8ClampedArray<ArrayBuffer> | null;
  bytes: Uint8Array<ArrayBuffer>;
}

export interface PackedObbResult {
  obbBytes: Uint8Array<ArrayBuffer>;
  filename: string;
  entryCount: number;
  entries: Array<{ name: string; size: number; crc32: number }>;
  engineMode: "rust-wasm" | "ts-fallback";
}

interface LogmmoWasmExports {
  memory: WebAssembly.Memory;
  wasm_alloc: (len: number) => number;
  wasm_dealloc: (ptr: number, len: number) => void;
  wasm_validate_rom: (ptr: number, len: number) => number;
  wasm_pack_obb: (ptr: number, len: number) => number;
  wasm_carve_intro_rgba: (ptr: number, len: number) => number;
  wasm_verify_obb: (ptr: number, len: number) => number;
  wasm_output_ptr: () => number;
  wasm_output_len: () => number;
  wasm_clear_output: () => void;
}

let cachedWasmPromise: Promise<LogmmoWasmExports | null> | null = null;

export async function loadLogmmoWasm(): Promise<LogmmoWasmExports | null> {
  if (typeof window === "undefined" || typeof WebAssembly === "undefined") {
    return null;
  }
  if (!cachedWasmPromise) {
    cachedWasmPromise = (async () => {
      try {
        const res = await fetch(WASM_PATH, { cache: "no-cache" });
        if (!res.ok) return null;
        const buf = await res.arrayBuffer();
        const instantiated = await WebAssembly.instantiate(buf, {});
        const ex = instantiated.instance.exports as unknown as Partial<LogmmoWasmExports>;
        if (
          ex.memory &&
          typeof ex.wasm_alloc === "function" &&
          typeof ex.wasm_dealloc === "function" &&
          typeof ex.wasm_validate_rom === "function" &&
          typeof ex.wasm_pack_obb === "function" &&
          typeof ex.wasm_carve_intro_rgba === "function" &&
          typeof ex.wasm_verify_obb === "function" &&
          typeof ex.wasm_output_ptr === "function" &&
          typeof ex.wasm_output_len === "function" &&
          typeof ex.wasm_clear_output === "function"
        ) {
          return ex as LogmmoWasmExports;
        }
        return null;
      } catch {
        return null;
      }
    })();
  }
  return cachedWasmPromise;
}

// IEEE 802.3 CRC-32 lookup table for fast client-side stored-ZIP OBB generation & verification.
const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) {
      c = (c & 1) !== 0 ? (0xedb88320 ^ (c >>> 1)) >>> 0 : c >>> 1;
    }
    table[i] = c >>> 0;
  }
  return table;
})();

export function crc32(data: Uint8Array): number {
  let crc = 0xffffffff;
  for (let i = 0; i < data.length; i++) {
    crc = (CRC32_TABLE[(crc ^ data[i]) & 0xff] ^ (crc >>> 8)) >>> 0;
  }
  return (crc ^ 0xffffffff) >>> 0;
}

export async function computeSha1Hex(buf: ArrayBuffer): Promise<string> {
  const hash = await crypto.subtle.digest("SHA-1", buf);
  return Array.from(new Uint8Array(hash))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

export function parseGbaHeader(bytes: Uint8Array): { title: string; code: string } {
  if (bytes.length < 0xb4) return { title: "UNKNOWN", code: "????" };
  const dec = new TextDecoder("ascii");
  const title = dec.decode(bytes.slice(0xa0, 0xac)).replace(/\0+$/, "");
  const code = dec.decode(bytes.slice(0xac, 0xb0)).replace(/\0+$/, "");
  return { title, code };
}

export function packStoredZipObb(
  files: Array<{ relPath: string; bytes: Uint8Array }>
): Uint8Array<ArrayBuffer> {
  const enc = new TextEncoder();
  const localParts: Uint8Array[] = [];
  const cdParts: Uint8Array[] = [];
  let offset = 0;

  for (const file of files) {
    const nameBytes = enc.encode(file.relPath);
    const data = file.bytes;
    const checksum = crc32(data);
    const dataLen = data.length;
    const nameLen = nameBytes.length;

    const lfh = new Uint8Array(30 + nameLen);
    const lv = new DataView(lfh.buffer);
    lv.setUint32(0, 0x04034b50, true);
    lv.setUint16(4, 20, true); // version needed 2.0
    lv.setUint16(6, 0, true); // flags
    lv.setUint16(8, 0, true); // compression method: STORE (0)
    lv.setUint16(10, 0, true); // mod time
    lv.setUint16(12, 0x0021, true); // mod date (1980-01-01)
    lv.setUint32(14, checksum, true);
    lv.setUint32(18, dataLen, true);
    lv.setUint32(22, dataLen, true);
    lv.setUint16(26, nameLen, true);
    lv.setUint16(28, 0, true); // extra len
    lfh.set(nameBytes, 30);

    const cdh = new Uint8Array(46 + nameLen);
    const cv = new DataView(cdh.buffer);
    cv.setUint32(0, 0x02014b50, true);
    cv.setUint16(4, 20, true); // version made by
    cv.setUint16(6, 20, true); // version needed
    cv.setUint16(8, 0, true); // flags
    cv.setUint16(10, 0, true); // STORE
    cv.setUint16(12, 0, true); // mod time
    cv.setUint16(14, 0x0021, true); // mod date
    cv.setUint32(16, checksum, true);
    cv.setUint32(20, dataLen, true);
    cv.setUint32(24, dataLen, true);
    cv.setUint16(28, nameLen, true);
    cv.setUint16(30, 0, true); // extra len
    cv.setUint16(32, 0, true); // comment len
    cv.setUint16(34, 0, true); // disk start
    cv.setUint16(36, 0, true); // internal attrs
    cv.setUint32(38, 0, true); // external attrs
    cv.setUint32(42, offset, true); // local header offset
    cdh.set(nameBytes, 46);

    localParts.push(lfh, data);
    cdParts.push(cdh);
    offset += lfh.length + dataLen;
  }

  const cdOffset = offset;
  let cdSize = 0;
  for (const part of cdParts) cdSize += part.length;

  const eocd = new Uint8Array(22);
  const ev = new DataView(eocd.buffer);
  ev.setUint32(0, 0x06054b50, true);
  ev.setUint16(4, 0, true);
  ev.setUint16(6, 0, true);
  ev.setUint16(8, files.length, true);
  ev.setUint16(10, files.length, true);
  ev.setUint32(12, cdSize, true);
  ev.setUint32(16, cdOffset, true);
  ev.setUint16(20, 0, true);

  const totalLen = cdOffset + cdSize + eocd.length;
  const out = new Uint8Array(totalLen);
  let cursor = 0;
  for (const part of localParts) {
    out.set(part, cursor);
    cursor += part.length;
  }
  for (const part of cdParts) {
    out.set(part, cursor);
    cursor += part.length;
  }
  out.set(eocd, cursor);
  return out;
}

export function verifyStoredZipObb(obbBytes: Uint8Array): {
  valid: boolean;
  entries: Array<{ name: string; size: number; crc32: number }>;
} {
  if (obbBytes.length < 22) return { valid: false, entries: [] };
  const dv = new DataView(obbBytes.buffer, obbBytes.byteOffset, obbBytes.byteLength);
  // Locate EOCD scanning backwards from end (handles zero or short comments).
  let eocdOffset = -1;
  const minScan = Math.max(0, obbBytes.length - 65557);
  for (let i = obbBytes.length - 22; i >= minScan; i--) {
    if (dv.getUint32(i, true) === 0x06054b50) {
      eocdOffset = i;
      break;
    }
  }
  if (eocdOffset < 0) return { valid: false, entries: [] };

  const totalEntries = dv.getUint16(eocdOffset + 10, true);
  const cdSize = dv.getUint32(eocdOffset + 12, true);
  const cdOffset = dv.getUint32(eocdOffset + 16, true);
  if (cdOffset + cdSize > eocdOffset) return { valid: false, entries: [] };

  const dec = new TextDecoder("utf-8");
  const entries: Array<{ name: string; size: number; crc32: number }> = [];
  let cdCursor = cdOffset;

  for (let i = 0; i < totalEntries; i++) {
    if (cdCursor + 46 > obbBytes.length || dv.getUint32(cdCursor, true) !== 0x02014b50) {
      return { valid: false, entries: [] };
    }
    const method = dv.getUint16(cdCursor + 10, true);
    const expectedCrc = dv.getUint32(cdCursor + 16, true);
    const compSize = dv.getUint32(cdCursor + 20, true);
    const uncompSize = dv.getUint32(cdCursor + 24, true);
    const nameLen = dv.getUint16(cdCursor + 28, true);
    const extraLen = dv.getUint16(cdCursor + 30, true);
    const commentLen = dv.getUint16(cdCursor + 32, true);
    const localOffset = dv.getUint32(cdCursor + 42, true);
    if (method !== 0 || compSize !== uncompSize) return { valid: false, entries: [] };

    const name = dec.decode(obbBytes.subarray(cdCursor + 46, cdCursor + 46 + nameLen));
    cdCursor += 46 + nameLen + extraLen + commentLen;

    if (localOffset + 30 > obbBytes.length || dv.getUint32(localOffset, true) !== 0x04034b50) {
      return { valid: false, entries: [] };
    }
    const lNameLen = dv.getUint16(localOffset + 26, true);
    const lExtraLen = dv.getUint16(localOffset + 28, true);
    const dataStart = localOffset + 30 + lNameLen + lExtraLen;
    if (dataStart + uncompSize > obbBytes.length) return { valid: false, entries: [] };
    const payload = obbBytes.subarray(dataStart, dataStart + uncompSize);
    if (crc32(payload) !== expectedCrc) return { valid: false, entries: [] };

    entries.push({ name, size: uncompSize, crc32: expectedCrc });
  }

  return { valid: true, entries };
}

function withWasmRom<T>(
  wasm: LogmmoWasmExports,
  romBytes: Uint8Array,
  fn: (ptr: number, len: number) => T
): T {
  const ptr = wasm.wasm_alloc(romBytes.length);
  if (!ptr) {
    throw new Error("WASM memory allocation failed");
  }
  try {
    new Uint8Array(wasm.memory.buffer, ptr, romBytes.length).set(romBytes);
    return fn(ptr, romBytes.length);
  } finally {
    wasm.wasm_dealloc(ptr, romBytes.length);
  }
}

export async function validateRomFile(file: File): Promise<RomInfo> {
  const buf = await file.arrayBuffer();
  const bytes = new Uint8Array(buf);
  const { title, code } = parseGbaHeader(bytes);
  const sha1 = await computeSha1Hex(buf);
  const jsValid = bytes.length === EXPECTED_ROM_BYTES && title === "DBZBUUSFURY" && code === "BG3E";

  let wasmValidated = false;
  let valid = jsValid;
  let introRgba: Uint8ClampedArray<ArrayBuffer> | null = null;

  const wasm = await loadLogmmoWasm();
  if (wasm) {
    const codeResult = withWasmRom(wasm, bytes, (ptr, len) => wasm.wasm_validate_rom(ptr, len));
    wasmValidated = true;
    valid = codeResult === 0;

    if (valid) {
      const introStatus = withWasmRom(wasm, bytes, (ptr, len) =>
        wasm.wasm_carve_intro_rgba(ptr, len)
      );
      if (introStatus === 0) {
        const outPtr = wasm.wasm_output_ptr();
        const outLen = wasm.wasm_output_len();
        if (outPtr !== 0 && outLen === 240 * 160 * 4) {
          const copy = new Uint8ClampedArray(outLen);
          copy.set(new Uint8Array(wasm.memory.buffer, outPtr, outLen));
          introRgba = copy;
        }
        wasm.wasm_clear_output();
      }
    }
  }

  return {
    name: file.name,
    size: bytes.length,
    title,
    code,
    sha1,
    valid,
    officialSha1Match: sha1 === EXPECTED_SHA1,
    wasmValidated,
    introRgba,
    bytes,
  };
}

export async function packAndroidObbClientSide(
  romBytes: Uint8Array,
  romMeta: { title: string; code: string; sha1: string }
): Promise<PackedObbResult> {
  const wasm = await loadLogmmoWasm();
  if (wasm) {
    const status = withWasmRom(wasm, romBytes, (ptr, len) => wasm.wasm_pack_obb(ptr, len));
    if (status === 0) {
      const outPtr = wasm.wasm_output_ptr();
      const outLen = wasm.wasm_output_len();
      const obbBytes = new Uint8Array(outLen);
      obbBytes.set(new Uint8Array(wasm.memory.buffer, outPtr, outLen));
      wasm.wasm_clear_output();

      const verifyPtr = wasm.wasm_alloc(obbBytes.length);
      let wasmCount = -1;
      if (verifyPtr) {
        try {
          new Uint8Array(wasm.memory.buffer, verifyPtr, obbBytes.length).set(obbBytes);
          wasmCount = wasm.wasm_verify_obb(verifyPtr, obbBytes.length);
        } finally {
          wasm.wasm_dealloc(verifyPtr, obbBytes.length);
        }
      }

      const parsed = verifyStoredZipObb(obbBytes);
      if (parsed.valid && wasmCount === parsed.entries.length) {
        return {
          obbBytes,
          filename: OBB_FILENAME,
          entryCount: parsed.entries.length,
          entries: parsed.entries,
          engineMode: "rust-wasm",
        };
      }
    }
  }

  const manifest = JSON.stringify(
    {
      format: "logmmo-byor-1",
      application_id: OBB_APPLICATION_ID,
      version_code: OBB_VERSION_CODE,
      obb_filename: OBB_FILENAME,
      game_title: romMeta.title,
      game_code: romMeta.code,
      rom_bytes: romBytes.length,
      rom_sha1: romMeta.sha1,
      official_us_sha1_match: romMeta.sha1 === EXPECTED_SHA1,
    },
    null,
    2
  );
  const enc = new TextEncoder();
  const obbBytes = packStoredZipObb([
    { relPath: "byor_manifest.json", bytes: enc.encode(`${manifest}\n`) },
  ]);
  const parsed = verifyStoredZipObb(obbBytes);
  return {
    obbBytes,
    filename: OBB_FILENAME,
    entryCount: parsed.entries.length,
    entries: parsed.entries,
    engineMode: "ts-fallback",
  };
}
