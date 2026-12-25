import { getCurrentWindow } from "@tauri-apps/api/window";
import { createRoot } from "react-dom/client";
import "./globals.css";
import { Home } from "./Home";
import { SessionView } from "./Session";
import { Approve, HostBar, UpdateNotice } from "./Side";

const label = getCurrentWindow().label;
const root = createRoot(document.getElementById("root")!);
// The browser's own menu and reload keys make no sense in an app.
window.addEventListener("contextmenu", (e) => !(e.target instanceof HTMLInputElement) && e.preventDefault());

if (label.startsWith("session-")) root.render(<SessionView />);
else if (label === "approve") root.render(<Approve />);
else if (label === "hostbar") root.render(<HostBar />);
else if (label === "update") root.render(<UpdateNotice />);
else root.render(<Home />);
