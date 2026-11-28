"use client";

import { useEffect } from "react";

export function PwaRegister() {
  useEffect(() => {
    if (typeof window === "undefined" || !("serviceWorker" in navigator)) return;
    navigator.serviceWorker
      .register("/logmmo/sw.js", { scope: "/logmmo/" })
      .catch(() => {
        // Non-fatal in local dev or restricted browser modes.
      });
  }, []);

  return null;
}
