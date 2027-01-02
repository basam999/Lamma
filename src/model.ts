export const KINDS = [
  "photos",
  "livePhotos",
  "videos",
  "liveVideos",
  "screenshots",
  "screenRecordings",
] as const;
export type Kind = (typeof KINDS)[number];
export type Item = {
  id: string;
  name: string;
  taken: string;
  kind: Kind;
  favorite: boolean;
  bytes: number;
  copied: boolean;
};
export type Gallery = { ticket: number; items: Item[] };
export type Need = {
  need: "trust" | "unlock" | "replug" | "failed";
  reason?: string;
};
type Connection =
  { state: "ready"; name: string } | { state: "waiting"; need: Need };
type Folder = {
  path: string;
  free: number;
  layout: "plain" | "months" | "dates";
};
export type FailedFile = {
  name: string;
  code: "read" | "changed" | "integrity" | "photo" | "video";
};
type Transfer = {
  bytes: number;
  totalBytes: number;
  imported: number;
  total: number;
  failed: number;
  skipped: number;
};
export type ImportResult = Transfer & {
  active: false;
  end: "done" | "failed" | "stopped" | "unplugged" | "full" | "destination";
  ticket: number;
  copiedIds: string[];
  photos: number;
  videos: number;
  converted: number;
  verified: number;
  elapsedMs: number;
  remaining: number;
  failures: FailedFile[];
};
type Progress = Transfer & {
  active: true;
  eta: number | null;
  name: string;
  converting: boolean;
};
export type Screen = {
  phone: Connection | null;
  serviceError: string | null;
  folder: Folder | null;
  suggested: string;
  scan: {
    ready: boolean;
    seen: number;
    metadata: boolean;
    missed: number;
    ticket: number;
    phase: string;
    failure?: string;
  } | null;
  resume?: "ready" | "missing" | "other" | "locked" | null;
  transfer: Progress | ImportResult | null;
};
export const initial: Screen = {
  phone: null,
  serviceError: null,
  folder: null,
  suggested: "",
  scan: null,
  transfer: null,
};
