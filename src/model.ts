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
  transfer: null | {
    active: boolean;
    bytes: number;
    totalBytes: number;
    eta?: number;
    name?: string;
    converting?: boolean;
    end?: string;
    reason?: string;
    imported: number;
    ticket?: number;
    copiedIds?: string[];
  };
};
export const initial: Screen = {
  phone: null,
  serviceError: null,
  folder: null,
  suggested: "",
  scan: null,
  transfer: null,
};
