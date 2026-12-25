import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";

export interface Settings {
  deviceName: string;
  hosting: boolean;
  allowAsk: boolean;
  allowControl: boolean;
  allowClipboard: boolean;
  allowFiles: boolean;
  internet: boolean;
  discoverable: boolean;
  openRouterPort: boolean;
  relayUrl: string;
  theme: "system" | "light" | "dark";
}
export interface Snapshot {
  address: string;
  password: string;
  hasUnattended: boolean;
  settings: Settings;
  sessions: { id: number; name: string; since: number; relayed: boolean; control: boolean }[];
  approval: { id: number; name: string; code: string } | null;
  recents: { address: string; name: string; key: string; last: number }[];
  online: boolean;
  trouble: string | null;
  autostart: boolean;
  elevated: boolean;
  version: string;
  /** Newer version on GitHub, if there is one. */
  update: string | null;
}
export interface Found {
  key: string;
  name: string;
  address: string;
  ip: string;
}

export const api = {
  snapshot: () => invoke<Snapshot>("snapshot"),
  saveSettings: (settings: Settings) => invoke("save_settings", { settings }),
  setAutostart: (on: boolean) => invoke("set_autostart", { on }),
  newPassword: () => invoke("new_password"),
  setUnattended: (password: string | null) => invoke("set_unattended", { password }),
  scan: () => invoke<Found[]>("scan"),
  hasSavedPassword: (address: string) => invoke<boolean>("has_saved_password", { address }),
  forget: (address: string) => invoke("forget", { address }),
  connect: (address: string, o: { password?: string; ask?: boolean; remember?: boolean }) =>
    invoke("connect", { address, password: o.password ?? null, ask: !!o.ask, remember: !!o.remember }),
  cancelConnect: () => invoke("cancel_connect"),
  sessionOpen: () => invoke<{ url: string; address: string }>("session_open"),
  sessionGrab: (on: boolean) => invoke("session_grab", { on }),
  kick: (id: number | null) => invoke("kick", { id }),
  answer: (id: number, accept: boolean, control: boolean) => invoke("answer", { id, accept, control }),
  openReceived: () => invoke("open_received"),
  restartElevated: () => invoke("restart_elevated"),
  checkUpdate: () => invoke<string | null>("check_update"),
  installUpdate: () => invoke("install_update"),
};

export function useTauriEvent<T>(name: string, fn: (v: T) => void) {
  useEffect(() => {
    const un = listen<T>(name, (e) => fn(e.payload));
    return () => void un.then((f) => f());
    // Handlers are stable setters or read refs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [name]);
}

/** Everything the windows show, refreshed whenever Rust says it changed. */
export function useSnapshot(): Snapshot | null {
  const [s, set] = useState<Snapshot | null>(null);
  const load = () => void api.snapshot().then(set);
  useEffect(load, []);
  useTauriEvent("changed", load);
  const theme = s?.settings.theme;
  useEffect(() => {
    if (!theme) return;
    const q = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => document.documentElement.classList.toggle("dark", theme === "dark" || (theme === "system" && q.matches));
    apply();
    q.addEventListener("change", apply);
    return () => q.removeEventListener("change", apply);
  }, [theme]);
  return s;
}
