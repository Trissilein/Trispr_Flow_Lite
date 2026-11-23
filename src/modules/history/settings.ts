// History in the settings window: its switch sits under Dictation; the history itself has its own window,
// reached from the last navigation entry "History ↗". The oldest dictations fall out after 2,000.
import type { FrontendModule } from "../index";

export const history: FrontendModule = {
  name: "history",
  title: "History",
  description: "Keeps your dictations on this PC. Nothing is sent anywhere.",
  order: 150,
  section: "dictation",
  external: true,
};
