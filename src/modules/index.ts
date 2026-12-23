// Frontend module registry. One line per module; deleting a module folder
// means deleting its line here. The settings window only mounts sections of
// modules that the Rust build reports in `get_status().modules`.
import { overlay } from "./overlay/settings";
import { refinement } from "./refinement/settings";
import { vad } from "./vad/settings";
import { history } from "./history/settings";
import { vocab } from "./vocab/settings";
import { liveTranscript } from "./live_transcript/settings";
import { chunking } from "./chunking/settings";
import { updater } from "./updater/settings";

export interface FrontendModule {
  /** Same name as `Module::name()` in Rust. */
  name: string;
  /** Heading of the module's settings group, e.g. "Overlay". */
  title?: string;
  /** One line next to the switch, at most about 70 characters: what the module does. */
  description?: string;
  /** More than fits in that line: a tooltip on a "?" after it. */
  help?: string;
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
  /** Position in the settings navigation; lower comes first (default 500). */
  order?: number;
  /** Heading in the navigation that the module's own section sits under ("Dictation", "Text"); none: "More". */
  category?: string;
  /**
   * ID of a settings section (e.g. "engine", or another module's name) that takes this module inside it
   * instead of giving it a section of its own: a closed fold with the switch in its title line, or one
   * row when the module has no `mountSettings`.
   */
  section?: string;
  /** The module has its own window: the navigation gets a last entry "<title> ↗" that opens it. */
  external?: boolean;
  /**
   * The Setup page (the updater's): mounted always, `onNeeded` hears whether anything must still be done, so the window
   * shows the page only while it is needed. Resolves true when it is needed now.
   */
  mountSetup?(host: HTMLElement, onNeeded: (needed: boolean, busy: boolean) => void): Promise<boolean>;
  /** Blocks this module puts into other sections, by section id. A block with `dataset.slot` goes into the `[data-slot]` element of that section, else it ends the section. */
  into?: Record<string, () => Promise<HTMLElement>>;
}

export const frontendModules: FrontendModule[] = [
  overlay,
  refinement,
  vad,
  history,
  vocab,
  liveTranscript,
  chunking,
  updater,
];
