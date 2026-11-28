"use client";

const DB_NAME = "logmmo-byor-storage";
const STORE_NAME = "roms";
const ROM_KEY = "buus-fury-us";

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    if (typeof indexedDB === "undefined") {
      reject(new Error("IndexedDB unavailable"));
      return;
    }
    const req = indexedDB.open(DB_NAME, 1);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE_NAME)) {
        db.createObjectStore(STORE_NAME);
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error("Failed to open IndexedDB"));
  });
}

export interface StoredRomRecord {
  name: string;
  bytes: Uint8Array;
  savedAt: number;
}

export async function saveLocalRom(name: string, bytes: Uint8Array): Promise<void> {
  const db = await openDb();
  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, "readwrite");
    tx.objectStore(STORE_NAME).put({ name, bytes, savedAt: Date.now() }, ROM_KEY);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error("Failed to save ROM locally"));
  });
}

export async function loadLocalRom(): Promise<StoredRomRecord | null> {
  const db = await openDb();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, "readonly");
    const req = tx.objectStore(STORE_NAME).get(ROM_KEY);
    req.onsuccess = () => resolve((req.result as StoredRomRecord | undefined) ?? null);
    req.onerror = () => reject(req.error ?? new Error("Failed to read stored ROM"));
  });
}

export async function clearLocalRom(): Promise<void> {
  const db = await openDb();
  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, "readwrite");
    tx.objectStore(STORE_NAME).delete(ROM_KEY);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error("Failed to clear stored ROM"));
  });
}
