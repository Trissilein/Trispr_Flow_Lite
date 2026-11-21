// Frontend module registry. One line per module; deleting a module folder
// means deleting its line here. The settings window only mounts sections of
// modules that the Rust build reports in `get_status().modules`.
import { overlay } from "./overlay/settings";
import { refinement } from "./refinement/settings";

export interface FrontendModule {
  /** Same name as `Module::name()` in Rust. */
  name: string;
  /** Renders the module's settings group into `host`. Optional. */
  mountSettings?(host: HTMLElement): void | Promise<void>;
}

export const frontendModules: FrontendModule[] = [overlay, refinement];
