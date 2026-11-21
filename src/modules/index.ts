// Frontend module registry. One line per module; deleting a module folder
// means deleting its line here. The settings window only mounts sections of
// modules that the Rust build reports in `get_status().modules`.
import { overlay } from "./overlay/settings";
import { refinement } from "./refinement/settings";
import { vad } from "./vad/settings";
import { history } from "./history/settings";
import { vocab } from "./vocab/settings";
import { liveTranscript } from "./live_transcript/settings";
import { updater } from "./updater/settings";

export interface FrontendModule {
  /** Same name as `Module::name()` in Rust. */
  name: string;
  /** Heading of the module's settings group, e.g. "Overlay". */
  title?: string;
  /** One line under the heading: what the module does. */
  description?: string;
  /**
   * Renders the module's settings group into `host`. Optional.
   *
   * Called for every module compiled into the build, also while the module
   * is switched off (`get_status().modules[i].enabled === false`): the group
   * must show its switch and stay usable without the module running, so
   * `moduleCall` answers "switched off" until it is enabled.
   */
  mountSettings?(host: HTMLElement): void | Promise<void>;
  /**
   * Called by the settings window after the module was switched on or off,
   * so the group can refresh without being mounted again. Optional.
   */
  onEnabledChange?(enabled: boolean): void;
  /**
   * Where the settings window puts the module's settings: inside the
   * Modules card (default) or as a group of its own (long content), with
   * its switch staying in the Modules card.
   */
  placement?: "card" | "group";
  /**
   * A card above all groups when something must be done first (the
   * updater's "setup needed" card). Resolves true when the card is shown.
   */
  mountSetup?(host: HTMLElement): Promise<boolean>;
}

export const frontendModules: FrontendModule[] = [
  overlay,
  refinement,
  vad,
  history,
  vocab,
  liveTranscript,
  updater,
];
