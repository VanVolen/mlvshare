import { Eye, MonitorUp, X } from "lucide-react";
import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, useSnapshot } from "./api";
import { Button, Logo, Toggle, UpdateBody } from "./ui";

/** "Ana wants to connect": the only way in without a password. */
export function Approve() {
  const s = useSnapshot();
  const a = s?.approval;
  const [control, setControl] = useState(true);
  const [ready, setReady] = useState(false);
  const id = a?.id;
  // A click or key meant for another program must not accept by accident.
  useEffect(() => {
    setReady(false);
    const t = window.setTimeout(() => setReady(true), 900);
    return () => window.clearTimeout(t);
  }, [id]);
  if (!s || !a) return null;
  const may = s.settings.allowControl;
  return (
    <div className="flex h-full flex-col border border-border bg-surface">
      <header data-tauri-drag-region className="mlv-sidebar-bg flex h-11 shrink-0 items-center gap-2 px-4 text-sm font-medium text-white">
        <Logo size={18} /> Connection request
      </header>
      <div className="flex flex-1 flex-col px-5 pt-4">
        <p className="text-base">
          Someone calling themselves <b className="selectable">{a.name}</b> wants to connect to this PC.
        </p>
        <div className="my-3 rounded-lg bg-bg px-4 py-2.5 text-center">
          <div className="font-display text-[26px] font-semibold tabular-nums tracking-wide">{a.code}</div>
          <div className="text-xs text-muted">They must see this same code. If not, decline.</div>
        </div>
        {may && <Toggle checked={control} onChange={setControl} label="Allow mouse and keyboard" />}
      </div>
      <div className="flex gap-2 px-5 pb-4">
        <Button className="h-9 flex-1" onClick={() => void api.answer(a.id, false, false)}>Decline</Button>
        <Button className="h-9 flex-1" variant="primary" disabled={!ready} onClick={() => void api.answer(a.id, true, may && control)}>Accept</Button>
      </div>
    </div>
  );
}

/** Always visible while somebody is connected to this PC. */
export function HostBar() {
  const s = useSnapshot();
  const list = s?.sessions ?? [];
  if (!list.length) return null;
  const names = list.map((x) => x.name).join(", ");
  const control = list.some((x) => x.control);
  return (
    <div data-tauri-drag-region className="mlv-sidebar-bg flex h-full items-center gap-3 border border-white/15 pl-4 pr-2 text-white">
      {control ? <MonitorUp size={17} className="pointer-events-none shrink-0" /> : <Eye size={17} className="pointer-events-none shrink-0" />}
      <div className="pointer-events-none min-w-0 flex-1 leading-tight">
        <div className="truncate text-sm font-medium" title={names}>{names}</div>
        <div className="text-2xs text-white/70">{control ? "is controlling this PC" : "is viewing this screen"}</div>
      </div>
      <button className="flex h-8 items-center gap-1.5 rounded bg-white/15 px-2.5 text-xs font-medium hover:bg-[#C42B1C]" onClick={() => void api.kick(null)}>
        <X size={14} /> Disconnect
      </button>
    </div>
  );
}

/** A newer version was found while the main window is closed. */
export function UpdateNotice() {
  const s = useSnapshot();
  if (!s?.update) return null;
  return (
    <div className="flex h-full flex-col border border-border bg-surface">
      <header data-tauri-drag-region className="mlv-sidebar-bg flex h-11 shrink-0 items-center gap-2 px-4 text-sm font-medium text-white">
        <Logo size={18} /> Update
      </header>
      <div className="flex-1 px-5 pt-4">
        <UpdateBody version={s.update} onLater={() => void getCurrentWindow().close()} />
      </div>
    </div>
  );
}
