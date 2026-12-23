// Chunking in the settings window: one switch on the General page, nothing to set.
import type { FrontendModule } from "../index";

export const chunking: FrontendModule = {
  name: "chunking",
  order: 160,
  section: "dictation",
  title: "Process long dictations while you speak",
  description: "Long dictations are prepared at your pauses, so the text appears sooner. Uses a bit more GPU.",
};
