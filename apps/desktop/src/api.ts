// Contrato com o lado Rust: src-tauri/src/commands.rs e session.rs.
import { invoke } from "@tauri-apps/api/core";

export type Resolution = "P480" | "P720" | "P900" | "P1080" | "P1440" | "P2160";
export type BitrateProfile = "Quality" | "Balanced" | "Saver";

export interface Quality {
  resolution: Resolution;
  fps: number;
  profile: BitrateProfile;
  cursor: boolean;
  sound: boolean;
}

export interface Neighbor {
  id: string;
  name: string;
}

export interface Program {
  id: string;
  name: string;
}

/** O que se ouve ao compartilhar uma tela inteira. */
export interface SoundChoice {
  /** Só `programs`. Falso: o computador todo. */
  limited: boolean;
  programs: Program[];
}

export type Update =
  | { type: "idle" | "unavailable" | "checking" | "current" }
  | { type: "downloading"; version: string; percent: number }
  | { type: "ready"; version: string }
  | { type: "failed"; error: string };

export interface Startup {
  name: string;
  quality: Quality;
  /** De 0 a 1. */
  volume: number;
  neighbors: Neighbor[];
  soundChoice: SoundChoice;
  version: string;
  update: Update;
  autoUpdate: boolean;
}

/** Regras da sala, escolhidas pelo anfitrião. */
export interface Rules {
  password: string | null;
  /** Perguntar sobre cada pessoa nova. Só pode ser falso com senha. */
  approval: boolean;
  /** `null`: sem limite. */
  capacity: number | null;
  visible: boolean;
}

export const openRules: Rules = { password: null, approval: true, capacity: null, visible: true };

export type Destination = { invite: string } | { neighbor: string };

export interface SourceItem {
  id: number;
  kind: "monitor" | "window";
  name: string;
  width: number;
  height: number;
  thumbnail: string | null;
}

export type Trust = "ask" | "trusted" | "blocked";

export interface Device {
  id: string;
  name: string;
  trust: Trust;
  lastSeen: number;
}

export interface LinkStats {
  mbps: number;
  rttMs: number | null;
  lossPercent: number | null;
  path: "lan" | "internet" | null;
}

export type Reachability = "lanOnly" | "connecting" | "ready" | "limited" | "offline";
export type EndReason =
  | "byUser"
  | "roomEnded"
  | "removed"
  | "replaced"
  | "passwordRequired"
  | "wrongPassword"
  | "failed";

export type Notice =
  | { type: "reachability"; state: Reachability }
  | { type: "requested"; id: number; peer: string; name: string; hasInvite: boolean }
  | { type: "joined"; peer: string; name: string }
  | { type: "left"; peer: string }
  | { type: "shareEnded"; error: string | null }
  | { type: "sending"; peer: string; fps: number; soundFailed: boolean; stats: LinkStats }
  | { type: "waitingApproval" }
  | { type: "entered"; room: string }
  | { type: "reconnecting" }
  | {
      type: "watching";
      width: number;
      height: number;
      fps: number;
      latencyMs: number | null;
      soundFailed: boolean;
      stats: LinkStats;
    }
  | { type: "ended"; reason: EndReason; error: string | null };

export interface Area {
  x: number;
  y: number;
  width: number;
  height: number;
}

export const api = {
  startup: () => invoke<Startup>("startup"),
  setName: (name: string) => invoke<string>("set_name", { name }),
  createRoom: (rules: Rules) => invoke<{ name: string; invite: string }>("create_room", { rules }),
  configureRoom: (rules: Rules) => invoke<void>("configure_room", { rules }),
  joinRoom: (destination: Destination, password: string | null) =>
    invoke<void>("join_room", { destination, password }),
  leaveRoom: () => invoke<void>("leave_room"),
  listSources: () => invoke<SourceItem[]>("list_sources"),
  share: (source: number, quality: Quality) => invoke<void>("share", { source, quality }),
  setSound: (enabled: boolean) => invoke<void>("set_sound", { enabled }),
  listPrograms: () => invoke<(Program & { playing: boolean })[]>("list_programs"),
  setSoundChoice: (choice: SoundChoice) => invoke<void>("set_sound_choice", { choice }),
  checkUpdate: () => invoke<void>("check_update"),
  setAutoUpdate: (enabled: boolean) => invoke<void>("set_auto_update", { enabled }),
  installUpdate: () => invoke<void>("install_update"),
  setVolume: (volume: number) => invoke<void>("set_volume", { volume }),
  stopSharing: () => invoke<void>("stop_sharing"),
  answerRequest: (id: number, accept: boolean, remember: boolean) =>
    invoke<void>("answer_request", { id, accept, remember }),
  removeParticipant: (id: string) => invoke<void>("remove_participant", { id }),
  renewInvite: () => invoke<string>("renew_invite"),
  listDevices: () => invoke<Device[]>("list_devices"),
  setTrust: (id: string, trust: Trust) => invoke<void>("set_trust", { id, trust }),
  placeVideo: (area: Area | null) => invoke<void>("place_video", { area }),
  setFullscreen: (fullscreen: boolean) => invoke<void>("set_fullscreen", { fullscreen }),
};

/** Erros do Rust chegam como texto. */
export function describe(error: unknown): string {
  const text = String(error);
  const sentence = text.charAt(0).toUpperCase() + text.slice(1);
  return /[.!?]$/.test(sentence) ? sentence : `${sentence}.`;
}
