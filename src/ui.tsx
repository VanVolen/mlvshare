import { clsx, type ClassValue } from "clsx";
import { Copy, Minus, Square, X } from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState, type ButtonHTMLAttributes, type InputHTMLAttributes, type ReactNode } from "react";
import { twMerge } from "tailwind-merge";
import { api } from "./api";

export const cn = (...c: ClassValue[]) => twMerge(clsx(c));

const WHITE = [
  "m114 93.73l1.7 1.14 2.02 0.4 2.01-0.4 1.71-1.14 77.11-77.11 1.7-1.14 2.02-0.4 2.01 0.4 1.71 1.14 1.14 1.71 0.4 2.01v140.6l-0.4 2.01-1.14 1.71-1.71 1.14-2.01 0.4h-17.1v-106.29l-64.76 64.77-1.71 1.14-2.02 0.4-2.01-0.4-1.71-1.14-85.2-85.2v-19.28l0.4-2.01 1.15-1.71 1.7-1.14 2.02-0.4 2.01 0.4 1.71 1.14z",
  "m27.76 101.84l21.53 21.52v42.45h-16.26l-2.02-0.4-1.7-1.14-1.15-1.71-0.4-2.01z",
];
const ACCENT = [
  "m27.76 84.96v-29.66l8.21 8.21 77.53 77.53 1.7 1.14 2.02 0.4 2.01-0.4 1.71-1.14 52.82-52.82v30.83l-52.23 52.23-1.71 1.14-2.01 0.4-2.01-0.4-1.71-1.14z",
  "m113.47 187.54l1.7 1.14 2.02 0.4 2.01-0.4 1.71-1.14 52.85-52.85v30.98l-52.83 52.82-1.7 1.14-2.02 0.4-2.01-0.4-1.71-1.14-52.68-52.68v-30.92z",
];

export function Logo({ size = 26, animate = false }: { size?: number; animate?: boolean }) {
  return (
    <svg viewBox="0 0 227 227" width={size} height={size} aria-hidden className={animate ? "mlv-logo-anim" : undefined}>
      {WHITE.map((d) => <path key={d} fill="#fff" fillRule="evenodd" d={d} />)}
      {ACCENT.map((d) => <path key={d} fill="#E0434F" fillRule="evenodd" d={d} />)}
    </svg>
  );
}

export function Spinner({ size = 14 }: { size?: number }) {
  return (
    <svg className="animate-spin" width={size} height={size} viewBox="0 0 24 24" fill="none" role="status" aria-label="Loading">
      <circle cx="12" cy="12" r="9" stroke="currentColor" strokeOpacity="0.2" strokeWidth="2.5" />
      <path d="M21 12a9 9 0 0 0-9-9" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" />
    </svg>
  );
}

const variants = {
  primary: "bg-accent text-accent-fg hover:bg-accent-hover shadow-panel",
  secondary: "bg-hover text-fg hover:bg-border/70",
  outline: "border border-border bg-surface text-fg hover:bg-hover",
  ghost: "text-fg hover:bg-hover",
  danger: "bg-danger text-white hover:bg-danger/90",
};

export function Button({ variant = "secondary", loading, icon, className, children, disabled, ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: keyof typeof variants; loading?: boolean; icon?: ReactNode }) {
  return (
    <button
      type="button"
      disabled={disabled || loading}
      className={cn("inline-flex h-8 select-none items-center justify-center gap-2 whitespace-nowrap rounded px-3 text-sm font-medium transition-colors disabled:pointer-events-none disabled:opacity-50", variants[variant], className)}
      {...rest}
    >
      {loading ? <Spinner /> : icon}
      {children}
    </button>
  );
}

export function IconButton({ label, className, children, ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return (
    <button type="button" aria-label={label} title={label} className={cn("inline-flex h-8 w-8 shrink-0 items-center justify-center rounded text-muted transition-colors hover:bg-hover hover:text-fg disabled:pointer-events-none disabled:opacity-40", className)} {...rest}>
      {children}
    </button>
  );
}

export function Input({ className, ...rest }: InputHTMLAttributes<HTMLInputElement>) {
  return (
    <input
      className={cn("h-9 w-full rounded border border-border bg-surface px-2.5 text-sm text-fg transition-colors placeholder:text-subtle hover:border-subtle/60 focus:border-accent/60 focus:outline-none focus:ring-2 focus:ring-accent/15 disabled:opacity-60", className)}
      spellCheck={false}
      autoComplete="off"
      {...rest}
    />
  );
}

export function Toggle({ checked, onChange, label, description, disabled }: { checked: boolean; onChange: (v: boolean) => void; label: string; description?: ReactNode; disabled?: boolean }) {
  return (
    <div className={cn("flex items-start justify-between gap-6 py-2", disabled && "opacity-60")}>
      <span className="flex flex-col">
        <span className="text-sm text-fg">{label}</span>
        {description && <span className="max-w-[52ch] text-xs text-muted">{description}</span>}
      </span>
      <button type="button" role="switch" aria-checked={checked} aria-label={label} disabled={disabled} onClick={() => onChange(!checked)} className={cn("relative mt-0.5 h-[18px] w-8 shrink-0 rounded-full transition-colors", checked ? "bg-accent" : "bg-subtle/50")}>
        <span className={cn("absolute left-0 top-[2px] h-[14px] w-[14px] rounded-full bg-white shadow transition-transform", checked ? "translate-x-[16px]" : "translate-x-[2px]")} />
      </button>
    </div>
  );
}

export function Card({ children, className }: { children: ReactNode; className?: string }) {
  return <section className={cn("rounded-2xl border border-border/70 bg-surface shadow-[0_1px_3px_rgba(0,0,0,0.04)]", className)}>{children}</section>;
}

export function Dialog({ title, description, onClose, children, footer }: { title: string; description?: ReactNode; onClose: () => void; children?: ReactNode; footer?: ReactNode }) {
  useEffect(() => {
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [onClose]);
  return (
    <div className="fixed inset-0 z-50 flex animate-fade-in items-center justify-center bg-black/30 p-6" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div role="dialog" aria-modal="true" aria-label={title} className="flex w-full max-w-md animate-pop-in flex-col overflow-hidden rounded-xl border border-border bg-surface shadow-pop">
        <div className="flex items-start justify-between gap-4 px-5 pb-2 pt-4">
          <div>
            <h2 className="font-display text-base font-semibold">{title}</h2>
            {description && <p className="mt-0.5 text-sm text-muted">{description}</p>}
          </div>
          <IconButton label="Close" className="-mr-1.5 -mt-1 h-7 w-7" onClick={onClose}><X size={16} /></IconButton>
        </div>
        <div className="px-5 py-2">{children}</div>
        {footer && <div className="mt-2 flex justify-end gap-2 border-t border-border px-5 py-3">{footer}</div>}
      </div>
    </div>
  );
}

export function WindowControls({ dark }: { dark?: boolean }) {
  const [max, setMax] = useState(false);
  useEffect(() => {
    const win = getCurrentWindow();
    const read = () => void win.isMaximized().then(setMax);
    read();
    const un = win.onResized(read);
    return () => void un.then((f) => f());
  }, []);
  const win = getCurrentWindow();
  const c = cn("flex h-full w-[46px] items-center justify-center transition-colors", dark ? "text-white/80 hover:bg-white/10 hover:text-white" : "text-muted hover:bg-hover hover:text-fg");
  return (
    <div className="flex h-full self-stretch">
      <button className={c} aria-label="Minimize" title="Minimize" onClick={() => void win.minimize()}><Minus size={16} strokeWidth={1.5} /></button>
      <button className={c} aria-label={max ? "Restore" : "Maximize"} title={max ? "Restore" : "Maximize"} onClick={() => void win.toggleMaximize()}>
        {max ? <Copy size={13} strokeWidth={1.5} className="-scale-x-100" /> : <Square size={13} strokeWidth={1.5} />}
      </button>
      <button className={cn(c, "hover:bg-[#C42B1C] hover:text-white")} aria-label="Close" title="Close" onClick={() => void win.close()}><X size={17} strokeWidth={1.5} /></button>
    </div>
  );
}

export const pretty = (a: string) => (/^\d{9}$/.test(a) ? a.replace(/(\d{3})(?=\d)/g, "$1 ") : a);

/** On success the installer closes the app, so only failures come back. */
export function UpdateBody({ version, onLater }: { version: string; onLater: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const install = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.installUpdate();
    } catch (e) {
      setError(String(e));
    }
    setBusy(false);
  };
  return (
    <>
      <p className="text-sm font-medium">MLV Share {version} is available</p>
      <p className="mt-1 text-xs text-muted">MLV Share restarts and open connections end. Windows asks for administrator rights, so someone must be at this PC.</p>
      {error && <p role="alert" className="mt-2 text-xs text-danger">{error}</p>}
      <div className="mt-3 flex justify-end gap-2">
        <Button variant="ghost" disabled={busy} onClick={onLater}>Later</Button>
        <Button variant="primary" loading={busy} onClick={() => void install()}>{busy ? "Downloading" : "Install and restart"}</Button>
      </div>
    </>
  );
}
