// Entry of the settings window (label "settings"). Placeholder until wave 2
// (settings agent) builds the real page. It proves the IPC path end to end.
import "../core/base.css";
import { getStatus } from "../core/ipc";
import { frontendModules } from "../modules";

async function main(): Promise<void> {
  const app = document.getElementById("app");
  if (!app) return;
  const status = await getStatus();
  const compiled = new Set(status.modules.map((m) => m.name));
  const h1 = document.createElement("h1");
  h1.textContent = "Trispr Flow Lite";
  const p = document.createElement("p");
  p.textContent = `Version ${status.version}. State: ${status.state}. Data folder: ${status.data_dir}.`;
  app.append(h1, p);
  for (const m of frontendModules) {
    if (!compiled.has(m.name) || !m.mountSettings) continue;
    const section = document.createElement("section");
    app.append(section);
    await m.mountSettings(section);
  }
}

void main();
