// The probe table of a chosen models folder (pure: tested in probe.test.mjs, Node 24 strips the types itself). The
// module sends one row per needed component; `settings.ts` draws them.

/** `found`: a match in the folder, used where it is; `installed`: already ours in it; `kept`: installed in the folder
 *  used until now, stays in use there; `download`: still to fetch into `path`. */
export interface ProbeRow {
  name: string;
  state: "found" | "installed" | "kept" | "download";
  /** Where it is, or the folder it will be put in. */
  path: string;
  size: number;
  /** A download: its kind subfolder does not exist yet and is created. */
  new: boolean;
}

export const gb = (bytes: number): string => (bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB` : bytes < 1e6 ? "<1 MB" : `${Math.round(bytes / 1e6)} MB`);

/** The status column: a tick for what is there, the size for what is fetched. */
export const status = (r: ProbeRow): string =>
  ({ found: "✓ found", installed: "✓ installed", kept: "✓ kept where it is", download: `↓ download ${gb(r.size)}` })[r.state];

/** The place column: where it is or goes, and whether a subfolder is created for it. */
export const place = (r: ProbeRow): string => (r.new ? `${r.path} (new subfolder)` : r.path);

/** The line under the table. */
export function summary(rows: ProbeRow[]): string {
  const get = rows.filter((r) => r.state === "download" && r.size > 0);
  return get.length ? `${get.length} download${get.length > 1 ? "s" : ""}, ${gb(get.reduce((n, r) => n + r.size, 0))}` : "Nothing to download";
}
