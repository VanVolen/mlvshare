import { ArrowRight, Check, Copy, Download, KeyRound, Laptop, MonitorSmartphone, RefreshCw, Settings as Cog, ShieldCheck, Trash2, Wifi } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { api, useSnapshot, useTauriEvent, type Found, type Settings, type Snapshot } from "./api";
import { Button, Card, cn, Dialog, IconButton, Input, Logo, pretty, Spinner, Toggle, UpdateBody, WindowControls } from "./ui";

type Page = "connect" | "thispc" | "settings";
interface Target {
  address: string;
  name?: string;
}

export function Home() {
  const s = useSnapshot();
  const [page, setPage] = useState<Page>("connect");
  const [target, setTarget] = useState<Target | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [later, setLater] = useState<string | null>(null);
  const [splash, setSplash] = useState<"show" | "fade" | "gone">("show");
  useTauriEvent<string>("notice", setNote);
  useEffect(() => {
    const a = window.setTimeout(() => setSplash("fade"), 900);
    const b = window.setTimeout(() => setSplash("gone"), 1200);
    return () => (window.clearTimeout(a), window.clearTimeout(b));
  }, []);
  useEffect(() => {
    if (!note) return;
    const t = window.setTimeout(() => setNote(null), 6000);
    return () => window.clearTimeout(t);
  }, [note]);

  return (
    <div className="flex h-full">
      <nav className="mlv-sidebar-bg flex w-[216px] shrink-0 flex-col text-white" aria-label="Main">
        <div data-tauri-drag-region className="flex h-[60px] shrink-0 items-center gap-2.5 px-5">
          <span className="pointer-events-none"><Logo /></span>
          <span className="pointer-events-none font-display text-[19px] font-semibold tracking-tight">MLV Share</span>
        </div>
        <div className="flex-1 px-2.5 pt-1">
          <Nav icon={<MonitorSmartphone size={18} strokeWidth={1.7} />} label="Connect" active={page === "connect"} onClick={() => setPage("connect")} />
          <Nav icon={<Laptop size={18} strokeWidth={1.7} />} label="This PC" active={page === "thispc"} onClick={() => setPage("thispc")} count={s?.sessions.length} />
        </div>
        <div className="mx-4 border-t border-white/10" />
        <div className="p-2.5 pb-3">
          <Nav icon={<Cog size={18} strokeWidth={1.7} />} label="Settings" active={page === "settings"} onClick={() => setPage("settings")} />
        </div>
      </nav>

      <main className="flex min-w-0 flex-1 flex-col">
        <header data-tauri-drag-region className="flex h-[52px] shrink-0 items-center gap-3 pl-6">
          {s && <Status s={s} />}
          <div data-tauri-drag-region className="h-full flex-1" />
          <WindowControls />
        </header>
        <div className="min-h-0 flex-1 overflow-y-auto px-6 pb-6">
          {s && page === "connect" && <Connect s={s} onPick={setTarget} />}
          {s && page === "thispc" && <ThisPc s={s} />}
          {s && page === "settings" && <SettingsPage s={s} onError={setNote} onUpdate={() => setLater(null)} />}
        </div>
      </main>

      {target && <Login target={target} onClose={() => setTarget(null)} />}
      <div className="fixed bottom-4 right-4 z-40 flex w-[380px] flex-col items-end gap-3">
        {note && <div role="status" className="animate-pop-in rounded-lg border border-border bg-raised px-4 py-3 text-sm shadow-pop">{note}</div>}
        {s?.update && s.update !== later && (
          <div role="status" className="w-full animate-pop-in rounded-lg border border-border bg-raised px-4 py-3 shadow-pop">
            <UpdateBody version={s.update} onLater={() => setLater(s.update)} />
          </div>
        )}
      </div>
      {splash !== "gone" && (
        <div aria-hidden className={cn("mlv-sidebar-bg fixed inset-0 z-[200] flex flex-col items-center justify-center gap-5 transition-opacity duration-300", splash === "fade" && "pointer-events-none opacity-0")}>
          <Logo size={112} animate />
          <div className="mlv-wordmark-anim font-display text-2xl font-semibold tracking-tight text-white">MLV Share</div>
        </div>
      )}
    </div>
  );
}

function Nav({ icon, label, active, onClick, count }: { icon: ReactNode; label: string; active: boolean; onClick: () => void; count?: number }) {
  return (
    <button
      onClick={onClick}
      aria-current={active ? "page" : undefined}
      className={cn("my-px flex h-10 w-full items-center gap-3 rounded-lg px-2.5 text-left text-[14.5px] outline-none transition-colors focus-visible:ring-2 focus-visible:ring-white/40", active ? "bg-white/[0.13] font-medium text-white" : "text-white/85 hover:bg-white/[0.07] hover:text-white")}
    >
      {icon}
      <span className="flex-1">{label}</span>
      {!!count && <span className="rounded-full bg-amber-400/90 px-2 py-px text-xs font-semibold text-black">{count}</span>}
    </button>
  );
}

function Status({ s }: { s: Snapshot }) {
  const [color, text, hint] = s.trouble
    ? ["bg-danger", "Network problem", s.trouble]
    : !s.settings.hosting
      ? ["bg-subtle", "Incoming connections are off", "Turn them on under Settings."]
      : !s.settings.internet
        ? ["bg-success", "Reachable on this network", "Internet access is turned off in Settings."]
        : s.online
          ? ["bg-success", "Reachable from anywhere", "Connected to a relay server, so the address works from other networks too."]
          : ["bg-warning", "Reachable on this network only", "No relay server can be reached. This network may be blocking them. See Settings, Internet access."];
  return (
    <span title={hint} className="flex items-center gap-2 text-xs text-muted">
      <span className={cn("h-2 w-2 rounded-full", color)} /> {text}
    </span>
  );
}

// ---------- Connect ----------

function Connect({ s, onPick }: { s: Snapshot; onPick: (t: Target) => void }) {
  const [address, setAddress] = useState("");
  const [found, setFound] = useState<Found[] | null>(null);
  const busy = useRef(false);
  const scan = useCallback(async () => {
    if (busy.current || document.visibilityState === "hidden") return;
    busy.current = true;
    try {
      setFound(await api.scan());
    } catch {
      setFound((f) => f ?? []);
    } finally {
      busy.current = false;
    }
  }, []);
  useEffect(() => {
    void scan();
    const t = window.setInterval(() => void scan(), 5000);
    return () => window.clearInterval(t);
  }, [scan]);

  const go = () => address.trim() && onPick({ address: address.trim() });
  const near = found ?? [];
  const recents = s.recents.filter((r) => !near.some((f) => f.address === r.address));
  const typed = (v: string) => {
    const digits = v.replace(/[\s-]/g, "");
    setAddress(/^\d{4,9}$/.test(digits) ? digits.replace(/(\d{3})(?=\d)/g, "$1 ") : v);
  };

  return (
    <div className="mx-auto flex max-w-[820px] flex-col gap-5">
      <Card className="mlv-pane-waves p-6">
        <h1 className="font-display text-xl font-semibold">Connect to a PC</h1>
        <form className="mt-4 flex gap-2.5" onSubmit={(e) => (e.preventDefault(), go())}>
          <Input
            autoFocus
            value={address}
            onChange={(e) => typed(e.target.value)}
            placeholder="Address, IP or PC name"
            aria-label="Address, IP or PC name"
            className="h-12 rounded-xl px-4 font-display text-lg tabular-nums"
          />
          <Button type="submit" variant="primary" disabled={!address.trim()} className="h-12 rounded-xl px-6 text-[15px]">
            Connect <ArrowRight size={17} />
          </Button>
        </form>
        <p className="mt-3 text-xs text-muted">
          This PC's address is <button className="font-medium tabular-nums text-fg hover:underline" title="Copy" onClick={() => void navigator.clipboard.writeText(s.address)}>{pretty(s.address)}</button>. Find its password under This PC.
        </p>
      </Card>

      <section>
        <div className="mb-2 flex items-center gap-2 px-1">
          <Wifi size={15} className="text-muted" />
          <h2 className="text-sm font-medium">On this network</h2>
          <IconButton label="Search again" className="ml-auto h-7 w-7" onClick={() => void scan()}><RefreshCw size={14} /></IconButton>
        </div>
        {found === null ? (
          <p className="flex items-center gap-2 px-1 text-sm text-muted"><Spinner /> Searching</p>
        ) : near.length ? (
          <div className="grid grid-cols-2 gap-2.5">
            {near.map((f) => <Pc key={f.key} name={f.name} sub={`${pretty(f.address)}  ·  ${f.ip}`} live onClick={() => onPick(f)} />)}
          </div>
        ) : (
          <p className="px-1 text-sm text-muted">No other PC with MLV Share is open here. Install it on the PC you want to reach, or type its address above.</p>
        )}
      </section>

      {recents.length > 0 && (
        <section>
          <h2 className="mb-2 px-1 text-sm font-medium">Recent</h2>
          <div className="grid grid-cols-2 gap-2.5">
            {recents.map((r) => (
              <Pc key={r.address} name={r.name} sub={pretty(r.address)} onClick={() => onPick(r)} onForget={() => void api.forget(r.address)} />
            ))}
          </div>
        </section>
      )}
    </div>
  );
}

function Pc({ name, sub, live, onClick, onForget }: { name: string; sub: string; live?: boolean; onClick: () => void; onForget?: () => void }) {
  return (
    <div className="group relative">
      <button onClick={onClick} className="flex w-full items-center gap-3 rounded-xl border border-border/70 bg-surface px-4 py-3 text-left transition-colors hover:border-accent/40 hover:bg-unread">
        <span className="relative flex h-10 w-10 shrink-0 items-center justify-center rounded-lg bg-accent-soft text-accent">
          <Laptop size={19} strokeWidth={1.7} />
          {live && <span className="absolute -right-0.5 -top-0.5 h-2.5 w-2.5 rounded-full border-2 border-surface bg-success" />}
        </span>
        <span className="min-w-0 pr-6">
          <span className="block truncate text-sm font-medium">{name}</span>
          <span className="block truncate text-xs tabular-nums text-muted">{sub}</span>
        </span>
      </button>
      {onForget && (
        <IconButton label={`Remove ${name} and its saved password`} className="absolute right-2 top-1/2 -translate-y-1/2 opacity-0 focus-visible:opacity-100 group-hover:opacity-100" onClick={onForget}>
          <Trash2 size={14} />
        </IconButton>
      )}
    </div>
  );
}

function Login({ target, onClose }: { target: Target; onClose: () => void }) {
  const [password, setPassword] = useState("");
  const [remember, setRemember] = useState(false);
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState<"password" | "ask" | null>(null);
  const [code, setCode] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useTauriEvent<string>("code", setCode);
  useEffect(() => {
    void api.hasSavedPassword(target.address).then(setSaved);
  }, [target.address]);

  const run = async (how: "password" | "ask") => {
    setBusy(how);
    setError(null);
    setCode(null);
    try {
      await api.connect(target.address, how === "ask" ? { ask: true } : password ? { password, remember } : {});
      onClose();
    } catch (e) {
      if (e !== "cancelled") setError(String(e));
      if (String(e).startsWith("Wrong password")) setSaved(false);
      setBusy(null);
    }
  };
  const close = () => {
    if (busy) void api.cancelConnect();
    onClose();
  };
  const name = target.name ?? pretty(target.address);

  if (busy === "ask")
    return (
      <Dialog title={`Waiting for ${name}`} onClose={close} footer={<Button onClick={close}>Cancel</Button>}>
        {code ? (
          <div className="rounded-lg bg-bg px-4 py-4 text-center">
            <div className="font-display text-[30px] font-semibold tabular-nums tracking-wide">{code}</div>
            <div className="mt-1 text-xs text-muted">Someone at that PC has to click Accept. The code there must match this one.</div>
          </div>
        ) : (
          <p className="flex items-center gap-2 py-3 text-sm text-muted"><Spinner /> Contacting the PC</p>
        )}
      </Dialog>
    );
  return (
    <Dialog
      title={`Connect to ${name}`}
      onClose={close}
      footer={
        <>
          <Button variant="ghost" className="mr-auto" disabled={!!busy} onClick={() => void run("ask")}>Ask for approval instead</Button>
          <Button variant="primary" loading={busy === "password"} disabled={!password && !saved} onClick={() => void run("password")}>Connect</Button>
        </>
      }
    >
      <form onSubmit={(e) => (e.preventDefault(), (password || saved) && !busy && void run("password"))}>
        <label className="text-xs font-medium text-muted" htmlFor="pw">Password shown on that PC</label>
        <Input id="pw" autoFocus type="password" value={password} onChange={(e) => setPassword(e.target.value)} placeholder={saved ? "Using the saved password" : ""} disabled={!!busy} className="mt-1 font-mono" />
        <label className="mt-3 flex items-center gap-2 text-sm">
          <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} className="h-3.5 w-3.5 accent-[rgb(var(--accent))]" />
          Remember it on this PC
        </label>
        <p className="mt-1 pl-[22px] text-xs text-muted">Useful for a permanent password. One-time passwords change after every visit.</p>
        {error && <p role="alert" className="mt-3 rounded bg-accent-soft px-3 py-2 text-sm text-danger">{error}</p>}
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

// ---------- This PC ----------

function CopyButton({ value, label }: { value: string; label: string }) {
  const [done, setDone] = useState(false);
  return (
    <IconButton
      label={label}
      onClick={() => {
        void navigator.clipboard.writeText(value);
        setDone(true);
        window.setTimeout(() => setDone(false), 1200);
      }}
    >
      {done ? <Check size={15} className="text-success" /> : <Copy size={15} />}
    </IconButton>
  );
}

function ThisPc({ s }: { s: Snapshot }) {
  const [editing, setEditing] = useState(false);
  return (
    <div className="mx-auto flex max-w-[820px] flex-col gap-5">
      <Card className="mlv-pane-waves p-6">
        <h1 className="font-display text-xl font-semibold">{s.settings.deviceName}</h1>
        <p className="mt-0.5 text-sm text-muted">Give these to someone you want to let in.</p>
        {s.settings.hosting ? (
          <div className="mt-5 grid grid-cols-2 gap-8">
            <div>
              <div className="text-xs font-medium text-muted">Address</div>
              <div className="mt-1 flex items-center gap-1">
                <span className="selectable font-display text-[28px] font-semibold tabular-nums leading-9">{pretty(s.address)}</span>
                <CopyButton value={s.address} label="Copy address" />
              </div>
            </div>
            <div>
              <div className="text-xs font-medium text-muted">One-time password</div>
              <div className="mt-1 flex items-center gap-1">
                <span className="selectable font-mono text-[24px] font-semibold leading-9">{s.password}</span>
                <CopyButton value={s.password} label="Copy password" />
                <IconButton label="New password" onClick={() => void api.newPassword()}><RefreshCw size={15} /></IconButton>
              </div>
            </div>
          </div>
        ) : (
          <p className="mt-4 text-sm">Incoming connections are turned off in Settings.</p>
        )}
      </Card>

      {s.sessions.length > 0 && (
        <Card className="p-5">
          <h2 className="mb-2 text-sm font-medium">Connected now</h2>
          {s.sessions.map((x) => (
            <div key={x.id} className="flex items-center gap-3 py-1.5 text-sm">
              <span className="font-medium">{x.name}</span>
              <span className="text-xs text-muted">{x.control ? "Controls this PC" : "Views only"}, since {new Date(x.since).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}{x.relayed && ", through a relay"}</span>
              <Button variant="outline" className="ml-auto h-7 px-2.5 text-xs" onClick={() => void api.kick(x.id)}>Disconnect</Button>
            </div>
          ))}
        </Card>
      )}

      <Card className="divide-y divide-border">
        <Row icon={<KeyRound size={18} />} title="Permanent password" text={s.hasUnattended ? "Set. Whoever knows it can connect at any time without anyone here." : "Not set. Set one to reach this PC when nobody is sitting at it."}>
          {s.hasUnattended && <Button variant="ghost" onClick={() => void api.setUnattended(null)}>Remove</Button>}
          <Button variant="outline" onClick={() => setEditing(true)}>{s.hasUnattended ? "Change" : "Set password"}</Button>
        </Row>
        <Row icon={<ShieldCheck size={18} />} title="Programs running as administrator" text={s.elevated ? "MLV Share runs as administrator, so they can be controlled remotely too." : "Windows ignores remote clicks in them unless MLV Share also runs as administrator."}>
          {!s.elevated && <Button variant="outline" onClick={() => void api.restartElevated().catch(() => {})}>Restart as administrator</Button>}
        </Row>
        <Row icon={<Download size={18} />} title="Received files" text="Files sent to this PC are saved in Downloads, MLV Share.">
          <Button variant="outline" onClick={() => void api.openReceived()}>Open folder</Button>
        </Row>
      </Card>
      {editing && <PermanentPassword onClose={() => setEditing(false)} />}
    </div>
  );
}

function Row({ icon, title, text, children }: { icon: ReactNode; title: string; text: string; children: ReactNode }) {
  return (
    <div className="flex items-center gap-4 px-5 py-4">
      <span className="text-muted">{icon}</span>
      <div className="min-w-0 flex-1">
        <div className="text-sm font-medium">{title}</div>
        <div className="max-w-[60ch] text-xs text-muted">{text}</div>
      </div>
      {children}
    </div>
  );
}

function PermanentPassword({ onClose }: { onClose: () => void }) {
  const [a, setA] = useState("");
  const [b, setB] = useState("");
  const [error, setError] = useState<string | null>(null);
  const save = async () => {
    if (a !== b) return setError("The two passwords are different.");
    try {
      await api.setUnattended(a);
      onClose();
    } catch (e) {
      setError(String(e));
    }
  };
  return (
    <Dialog title="Permanent password" description="Whoever knows it gets full control of this PC. Use at least 10 characters and no password you use elsewhere." onClose={onClose} footer={<><Button variant="ghost" onClick={onClose}>Cancel</Button><Button variant="primary" disabled={!a || !b} onClick={() => void save()}>Save password</Button></>}>
      <form className="flex flex-col gap-3" onSubmit={(e) => (e.preventDefault(), void save())}>
        <label className="text-xs font-medium text-muted">New password<Input autoFocus type="password" value={a} onChange={(e) => setA(e.target.value)} className="mt-1" /></label>
        <label className="text-xs font-medium text-muted">Repeat it<Input type="password" value={b} onChange={(e) => setB(e.target.value)} className="mt-1" /></label>
        {error && <p role="alert" className="text-sm text-danger">{error}</p>}
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

// ---------- Settings ----------

function SettingsPage({ s, onError, onUpdate }: { s: Snapshot; onError: (e: string) => void; onUpdate: () => void }) {
  const [name, setName] = useState(s.settings.deviceName);
  const [relay, setRelay] = useState(s.settings.relayUrl);
  const set = (patch: Partial<Settings>) => void api.saveSettings({ ...s.settings, ...patch }).catch((e) => onError(String(e)));
  const t = s.settings;
  return (
    <div className="mx-auto flex max-w-[820px] flex-col gap-5">
      <h1 className="font-display text-xl font-semibold">Settings</h1>
      {s.sessions.length > 0 && <p className="-mt-3 text-sm text-warning">Changing the PC name or a network setting disconnects the current session.</p>}
      <Section title="General">
        <div className="flex items-center justify-between gap-6 py-2">
          <span className="text-sm">Name of this PC</span>
          <Input className="h-8 w-60" value={name} maxLength={48} onChange={(e) => setName(e.target.value)} onBlur={() => name !== t.deviceName && set({ deviceName: name })} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} aria-label="Name of this PC" />
        </div>
        <Toggle label="Start with Windows" description="Starts in the tray, so this PC stays reachable after you sign in." checked={s.autostart} onChange={(v) => void api.setAutostart(v).catch((e) => onError(String(e)))} />
        <div className="flex items-center justify-between gap-6 py-2">
          <span className="text-sm">Appearance</span>
          <div className="flex rounded bg-hover p-0.5" role="radiogroup" aria-label="Appearance">
            {(["system", "light", "dark"] as const).map((v) => (
              <button key={v} role="radio" aria-checked={t.theme === v} onClick={() => set({ theme: v })} className={cn("h-7 rounded px-3 text-xs capitalize", t.theme === v ? "bg-surface font-medium shadow-panel" : "text-muted hover:text-fg")}>{v}</button>
            ))}
          </div>
        </div>
      </Section>
      <Section title="Who may connect to this PC">
        <Toggle label="Accept connections" description="Every connection needs a password or your approval." checked={t.hosting} onChange={(hosting) => set({ hosting })} />
        <Toggle label="Allow approval requests" description="People without a password can ask, and you click Accept or Decline." checked={t.allowAsk} disabled={!t.hosting} onChange={(allowAsk) => set({ allowAsk })} />
        <Toggle label="Mouse and keyboard" checked={t.allowControl} disabled={!t.hosting} onChange={(allowControl) => set({ allowControl })} />
        <Toggle label="Shared clipboard" description="Text copied on either PC during a session can be pasted on the other." checked={t.allowClipboard} disabled={!t.hosting || !t.allowControl} onChange={(allowClipboard) => set({ allowClipboard })} />
        <Toggle label="File transfer" checked={t.allowFiles} disabled={!t.hosting || !t.allowControl} onChange={(allowFiles) => set({ allowFiles })} />
      </Section>
      <Section title="Local network">
        <Toggle label="Show this PC to others" description="Lists it under On this network and lets people connect by its IP or name." checked={t.discoverable} disabled={!t.hosting} onChange={(discoverable) => set({ discoverable })} />
      </Section>
      <Section title="Internet access">
        <Toggle label="Reachable from other networks" description="Makes the 9-digit address work from anywhere. Uses free public relay servers run by n0, the makers of iroh. They pass on encrypted data and cannot read it." checked={t.internet} onChange={(internet) => set({ internet })} />
        <Toggle label="Open a port in the router" description="Asks the router to let connections in directly (UPnP). Faster, and works without a relay if the router allows it. Publishes this network's public IP under your address." checked={t.openRouterPort} disabled={!t.internet} onChange={(openRouterPort) => set({ openRouterPort })} />
        <div className="flex items-start justify-between gap-6 py-2">
          <span className="flex flex-col">
            <span className="text-sm">Own relay server</span>
            <span className="max-w-[46ch] text-xs text-muted">Leave empty for the public ones. Use the same address on every PC.</span>
          </span>
          <Input className="h-8 w-60" value={relay} placeholder="https://relay.example.com" disabled={!t.internet} onChange={(e) => setRelay(e.target.value)} onBlur={() => relay.trim() !== t.relayUrl && set({ relayUrl: relay.trim() })} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} aria-label="Own relay server" />
        </div>
      </Section>
      <Updates s={s} onUpdate={onUpdate} />
    </div>
  );
}

function Updates({ s, onUpdate }: { s: Snapshot; onUpdate: () => void }) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<string | null>(null);
  const check = async () => {
    setBusy(true);
    try {
      const v = await api.checkUpdate();
      setResult(v ? `Version ${v} is available.` : "You have the latest version.");
      if (v) onUpdate();
    } catch (e) {
      setResult(String(e));
    }
    setBusy(false);
  };
  return (
    <Section title="Updates">
      <div className="flex items-center justify-between gap-6 py-2">
        <span className="flex flex-col">
          <span className="text-sm">MLV Share {s.version}</span>
          <span role="status" className="max-w-[52ch] text-xs text-muted">{result ?? "Looks for a new version on GitHub at every start and every 6 hours."}</span>
        </span>
        <Button variant="outline" loading={busy} onClick={() => void check()}>Check for updates</Button>
      </div>
    </Section>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <Card className="px-5 py-3">
      <h2 className="pb-1 pt-1 text-xs font-medium text-muted">{title}</h2>
      {children}
    </Card>
  );
}
