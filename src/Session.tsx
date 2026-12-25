import { getCurrentWindow } from "@tauri-apps/api/window";
import { Eye, FileDown, Gauge, Keyboard, Maximize, Minimize, Monitor, MousePointer2, Power, ScanLine } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { api, useSnapshot } from "./api";
import { scan } from "./scancodes";
import { Button, cn, Logo, pretty, Spinner, WindowControls } from "./ui";

interface Display { index: number; name: string; w: number; h: number }
interface Info { name: string; displays: Display[]; display: number; control: boolean; clipboard: boolean; files: boolean }
interface Stat { fps: number; kbps: number; encodeMs: number; latencyMs: number; encoder: string; decodeMs: number }
type Q = "smooth" | "balanced" | "sharp";

const STATUS: Record<string, string> = {
  secure: "That PC shows the lock screen or a Windows security prompt, which cannot be shared. The picture returns when someone there closes it.",
  nodisplay: "That PC has no active display. Turn its monitor on or plug one in.",
  error: "Screen capture keeps failing on that PC. Trying again.",
};

export function SessionView() {
  useSnapshot(); // applies the theme
  const [info, setInfo] = useState<Info | null>(null);
  const [address, setAddress] = useState("");
  const [stat, setStat] = useState<Stat | null>(null);
  const [net, setNet] = useState<{ relayed: boolean; rtt: number } | null>(null);
  const [status, setStatus] = useState("wait");
  const [ended, setEnded] = useState<string | null>(null);
  const [notes, setNotes] = useState<{ id: number; text: string }[]>([]);
  const [size, setSize] = useState<{ w: number; h: number } | null>(null);
  const [viewOnly, setViewOnly] = useState(false);
  const [fit, setFit] = useState(true);
  const [full, setFull] = useState(false);
  const [bar, setBar] = useState(false);
  const [quality, setQuality] = useState<Q>((localStorage.getItem("quality") as Q) || "balanced");
  const [fps, setFps] = useState(Number(localStorage.getItem("fps")) || 60);

  const canvas = useRef<HTMLCanvasElement>(null);
  const dot = useRef<HTMLImageElement>(null);
  const worker = useRef<Worker | null>(null);
  const lastMove = useRef(0);
  const hot = useRef({ x: 0, y: 0 });
  const control = !!info?.control && !viewOnly && !ended;
  const controlRef = useRef(control);
  controlRef.current = control;

  const send = useCallback((msg: unknown) => worker.current?.postMessage({ type: "send", msg }), []);
  const note = useCallback((text: string) => {
    const id = Date.now() + Math.random();
    setNotes((n) => [...n.slice(-3), { id, text }]);
    window.setTimeout(() => setNotes((n) => n.filter((x) => x.id !== id)), 5000 + text.length * 40);
  }, []);

  useEffect(() => {
    if (worker.current) return;
    const w = new Worker(new URL("./decoder.worker.ts", import.meta.url), { type: "module" });
    worker.current = w;
    w.onmessage = (e) => {
      const m = e.data;
      if (m.type === "size") return setSize({ w: m.w, h: m.h });
      if (m.type === "closed") return setEnded((x) => x ?? "The session ended.");
      const v = m.msg;
      switch (v.t) {
        case "info":
          setInfo(v);
          send({ t: "quality", q: quality, fps });
          break;
        case "stat": setStat(v); break;
        case "net": setNet(v); break;
        case "status": setStatus(v.s); break;
        case "notice": note(v.text); break;
        case "ended": setEnded(v.why); break;
        case "cursor": {
          hot.current = { x: v.hx, y: v.hy };
          const url = `data:image/png;base64,${v.png}`;
          const c = canvas.current;
          // Shown one image pixel per screen pixel, whatever the scaling here.
          const r = window.devicePixelRatio || 1;
          if (c) c.style.setProperty("--remote-cursor", `image-set(url("${url}") ${r}x) ${Math.round(v.hx / r)} ${Math.round(v.hy / r)}, default`);
          if (dot.current) dot.current.src = url;
          break;
        }
        case "pos": pointer(v); break;
      }
    };
    const off = canvas.current!.transferControlToOffscreen();
    api.sessionOpen().then(
      (b) => {
        setAddress(b.address);
        w.postMessage({ type: "start", canvas: off, url: b.url }, [off]);
      },
      (e) => setEnded(String(e)),
    );
    // Runs once per window.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /** The other side's pointer, shown when it is not us moving it. */
  const pointer = (v: { x: number; y: number; v: boolean }) => {
    const img = dot.current, c = canvas.current;
    if (!img || !c) return;
    const mine = controlRef.current && performance.now() - lastMove.current < 700;
    img.style.display = v.v && !mine ? "block" : "none";
    const dpr = window.devicePixelRatio || 1;
    img.style.transform = `translate(${c.offsetLeft + v.x * c.offsetWidth}px, ${c.offsetTop + v.y * c.offsetHeight}px) scale(${1 / dpr})`;
  };

  // ---- input ----
  const at = (e: { clientX: number; clientY: number }) => {
    const r = canvas.current!.getBoundingClientRect();
    return { x: Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)), y: Math.min(1, Math.max(0, (e.clientY - r.top) / r.height)) };
  };
  useEffect(() => {
    const c = canvas.current!;
    if (!control) return;
    // The page only reports a second button as a change during a move, and
    // cancelling pointerdown stops mouse events altogether. So compare which
    // buttons are down with what the other PC was told.
    let down = 0;
    let last = { x: 0, y: 0 };
    const buttons = (now: number) => {
      [1, 4, 2, 8, 16].forEach((bit, b) => {
        if ((now ^ down) & bit) send({ t: "button", b, d: !!(now & bit), ...last });
      });
      down = now;
    };
    const move = (e: PointerEvent) => {
      lastMove.current = performance.now();
      if (dot.current) dot.current.style.display = "none";
      last = at(e);
      send({ t: "move", ...last });
      // A drag that began outside the picture is not for the other PC.
      if (down) buttons(e.buttons);
    };
    const press = (e: PointerEvent) => {
      e.preventDefault();
      c.setPointerCapture(e.pointerId);
      last = at(e);
      buttons(e.buttons);
    };
    const lift = (e: PointerEvent) => {
      if (!down) return;
      last = at(e);
      buttons(e.buttons);
    };
    const lost = () => buttons(0);
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      const w = e as WheelEvent & { wheelDeltaX: number; wheelDeltaY: number };
      let [dx, dy] = [Math.round(-w.wheelDeltaX), Math.round(w.wheelDeltaY)];
      // Shift turned it sideways here; the other PC sees Shift itself.
      if (e.shiftKey && !dy) [dx, dy] = [0, -dx];
      send({ t: "wheel", dx, dy });
    };
    // Normally Rust takes the keys before the page sees them (keys.rs).
    const key = (d: boolean) => (e: KeyboardEvent) => {
      const k = scan(e.code);
      if (!k || e.code.endsWith("Lock")) return;
      e.preventDefault();
      e.stopPropagation();
      send({ t: "key", ...k, d, l: (e.getModifierState("CapsLock") ? 1 : 0) | (e.getModifierState("NumLock") ? 2 : 0) });
    };
    const kd = key(true), ku = key(false);
    const release = () => {
      down = 0;
      send({ t: "releaseAll" });
    };
    c.addEventListener("pointermove", move);
    c.addEventListener("pointerdown", press);
    c.addEventListener("pointerup", lift);
    c.addEventListener("lostpointercapture", lost);
    c.addEventListener("wheel", wheel, { passive: false });
    window.addEventListener("keydown", kd, true);
    window.addEventListener("keyup", ku, true);
    window.addEventListener("blur", release);
    return () => {
      release();
      c.removeEventListener("pointermove", move);
      c.removeEventListener("pointerdown", press);
      c.removeEventListener("pointerup", lift);
      c.removeEventListener("lostpointercapture", lost);
      c.removeEventListener("wheel", wheel);
      window.removeEventListener("keydown", kd, true);
      window.removeEventListener("keyup", ku, true);
      window.removeEventListener("blur", release);
    };
  }, [control, send]);

  // All keys, Win+D and Alt+Tab included, while this window is in front.
  useEffect(() => {
    if (info) void api.sessionGrab(control);
  }, [control, info]);

  const pickQuality = (q: Q, f: number) => {
    setQuality(q);
    setFps(f);
    localStorage.setItem("quality", q);
    localStorage.setItem("fps", String(f));
    send({ t: "quality", q, fps: f });
  };
  const fullscreen = (on: boolean) => {
    setFull(on);
    setBar(false);
    void getCurrentWindow().setFullscreen(on);
  };
  const press = (codes: string[]) => {
    for (const c of codes) send({ t: "key", ...scan(c)!, d: true });
    for (const c of [...codes].reverse()) send({ t: "key", ...scan(c)!, d: false });
  };

  const toolbar = (
    <header data-tauri-drag-region className={cn("mlv-sidebar-bg z-20 flex h-11 shrink-0 items-center gap-1 pl-3 text-white", full && "fixed inset-x-0 top-0 shadow-pop transition-transform", full && !bar && "-translate-y-full")} onPointerLeave={() => setBar(false)}>
      <span className="pointer-events-none"><Logo size={18} /></span>
      <span className="pointer-events-none ml-1.5 max-w-[200px] truncate text-sm font-medium">{info?.name ?? "MLV Share"}</span>
      {stat && net && (
        <span
          className="ml-2 flex items-center gap-1.5 rounded-full bg-white/10 px-2 py-0.5 text-2xs tabular-nums text-white/85"
          title={`Network ${net.rtt.toFixed(1)} ms, encode ${stat.encodeMs.toFixed(1)} ms, decode ${stat.decodeMs.toFixed(1)} ms\n${size?.w} x ${size?.h}, ${stat.fps} fps, ${(stat.kbps / 1000).toFixed(1)} Mbit/s\n${stat.encoder}`}
        >
          <span className={cn("h-1.5 w-1.5 rounded-full", stat.latencyMs < 60 ? "bg-emerald-400" : stat.latencyMs < 150 ? "bg-amber-400" : "bg-red-400")} />
          {Math.round(stat.latencyMs)} ms {net.relayed ? "via relay" : "direct"}
        </span>
      )}
      <div data-tauri-drag-region className="h-full flex-1" />
      {info && !ended && (
        <>
          {info.displays.length > 1 && (
            <Pick icon={<Monitor size={15} />} label="Display" value={String(info.display)} options={info.displays.map((d) => [String(d.index), `${d.name} (${d.w} x ${d.h})`])} onPick={(v) => (setInfo({ ...info, display: Number(v) }), send({ t: "display", i: Number(v) }))} />
          )}
          <Pick icon={<Gauge size={15} />} label="Quality" value={`${quality} ${fps}`} options={[["smooth 60", "Smooth, for slow networks"], ["balanced 60", "Balanced"], ["sharp 60", "Sharp"], ["sharp 120", "Sharp, up to 120 fps"]]} onPick={(v) => { const [q, f] = v.split(" "); pickQuality(q as Q, Number(f)); }} />
          <Tool label={fit ? "Show at actual size" : "Fit to window"} on={!fit} onClick={() => setFit(!fit)}><ScanLine size={16} /></Tool>
          {info.control && (
            <>
              <Tool label={viewOnly ? "Take control" : "View only"} on={viewOnly} onClick={() => setViewOnly(!viewOnly)}>{viewOnly ? <Eye size={16} /> : <MousePointer2 size={16} />}</Tool>
              <Tool label="Open Task Manager there (Ctrl+Shift+Esc)" disabled={!control} onClick={() => press(["ControlLeft", "ShiftLeft", "Escape"])}><Keyboard size={16} /></Tool>
            </>
          )}
          {info.files && <Tool label="Get the files copied on that PC (Ctrl+C there first)" onClick={() => send({ t: "getFiles" })}><FileDown size={16} /></Tool>}
          <Tool label={full ? "Leave full screen" : "Full screen"} onClick={() => fullscreen(!full)}>{full ? <Minimize size={16} /> : <Maximize size={16} />}</Tool>
          <button className="ml-1 mr-1 flex h-7 items-center gap-1.5 rounded bg-accent px-2.5 text-xs font-medium hover:bg-accent-hover" onClick={() => void getCurrentWindow().close()}><Power size={13} /> Disconnect</button>
        </>
      )}
      <WindowControls dark />
    </header>
  );

  return (
    <div className="flex h-full flex-col bg-[#0f0b0d]">
      {toolbar}
      {full && !bar && <div className="fixed inset-x-0 top-0 z-10 h-[3px]" onPointerEnter={() => setBar(true)} />}
      <div className={cn("relative min-h-0 flex-1", fit ? "overflow-hidden" : "overflow-auto")}>
        <Stage size={size} fit={fit}>
          <canvas ref={canvas} className="block h-full w-full touch-none" style={{ cursor: control ? "var(--remote-cursor, default)" : "default" }} />
        </Stage>
        <img ref={dot} alt="" className="pointer-events-none absolute left-0 top-0 origin-top-left" style={{ display: "none", marginLeft: 0 }} />
        {!size && !ended && (
          <div className="absolute inset-0 flex items-center justify-center gap-2.5 text-sm text-white/75"><Spinner size={18} /> {STATUS[status] ?? "Waiting for the first picture"}</div>
        )}
        {size && STATUS[status] && !ended && <div className="absolute inset-x-0 top-4 mx-auto w-fit max-w-lg rounded-lg bg-black/80 px-4 py-2.5 text-center text-sm text-white">{STATUS[status]}</div>}
        {ended && (
          <div className="absolute inset-0 flex animate-fade-in items-center justify-center bg-black/60">
            <div className="flex w-80 flex-col items-center gap-1 rounded-xl border border-border bg-surface p-6 text-center shadow-pop">
              <h2 className="font-display text-base font-semibold">Disconnected</h2>
              <p className="text-sm text-muted">{ended}</p>
              {address && <p className="text-xs tabular-nums text-subtle">{info?.name}, {pretty(address)}</p>}
              <Button variant="primary" className="mt-4" autoFocus onClick={() => void getCurrentWindow().close()}>Close</Button>
            </div>
          </div>
        )}
        <div className="pointer-events-none absolute bottom-4 right-4 flex flex-col items-end gap-2" aria-live="polite">
          {notes.map((n) => <div key={n.id} className="max-w-sm animate-pop-in rounded-lg bg-black/80 px-4 py-2.5 text-sm text-white">{n.text}</div>)}
        </div>
      </div>
    </div>
  );
}

/** Largest box with the picture's proportions, or its real pixel size. */
function Stage({ size, fit, children }: { size: { w: number; h: number } | null; fit: boolean; children: ReactNode }) {
  const outer = useRef<HTMLDivElement>(null);
  const [box, setBox] = useState({ w: 0, h: 0 });
  useEffect(() => {
    const o = new ResizeObserver(([e]) => setBox({ w: e!.contentRect.width, h: e!.contentRect.height }));
    o.observe(outer.current!);
    return () => o.disconnect();
  }, []);
  const dpr = window.devicePixelRatio || 1;
  let style = { width: 0, height: 0 };
  if (size) {
    const k = fit ? Math.min(box.w / size.w, box.h / size.h) : 1 / dpr;
    // Whole screen pixels keep text crisp when the sizes match.
    style = { width: Math.round(size.w * k * dpr) / dpr, height: Math.round(size.h * k * dpr) / dpr };
  }
  return (
    <div ref={outer} className="absolute inset-0 flex">
      <div className="m-auto shrink-0" style={style}>{children}</div>
    </div>
  );
}

function Tool({ label, on, children, ...rest }: { label: string; on?: boolean; children: ReactNode; onClick: () => void; disabled?: boolean }) {
  return (
    <button aria-label={label} title={label} className={cn("flex h-8 w-8 items-center justify-center rounded text-white/80 hover:bg-white/10 hover:text-white disabled:opacity-40", on && "bg-white/20 text-white")} {...rest}>
      {children}
    </button>
  );
}

function Pick({ icon, label, value, options, onPick }: { icon: ReactNode; label: string; value: string; options: [string, string][]; onPick: (v: string) => void }) {
  return (
    <label className="flex h-8 items-center gap-1.5 rounded pl-2 text-xs text-white/85 hover:bg-white/10" title={label}>
      {icon}
      <select aria-label={label} value={value} onChange={(e) => (onPick(e.target.value), e.target.blur())} className="max-w-[150px] cursor-pointer bg-transparent pr-1 outline-none [&>option]:text-black">
        {options.map(([v, t]) => <option key={v} value={v}>{t}</option>)}
      </select>
    </label>
  );
}
