// Estado da sala, derivado só dos avisos do lado Rust.
import type { EndReason, LinkStats, Notice, Reachability, Rules, SourceItem } from "./api";

export interface Person {
  peer: string;
  name: string;
  fps: number;
  stats: LinkStats | null;
}

export interface Request {
  id: number;
  peer: string;
  name: string;
  hasInvite: boolean;
}

export interface HostRoom {
  role: "host";
  name: string;
  invite: string;
  rules: Rules;
  reachability: Reachability;
  people: Person[];
  requests: Request[];
  sharing: SourceItem | null;
  /** O Windows não deixou capturar o som. O vídeo segue. */
  soundFailed: boolean;
}

export interface Picture {
  width: number;
  height: number;
  fps: number;
  latencyMs: number | null;
  soundFailed: boolean;
  stats: LinkStats;
}

export interface GuestRoom {
  role: "guest";
  name: string | null;
  phase: "connecting" | "approval" | "inside" | "reconnecting" | "locked";
  wrongPassword: boolean;
  picture: Picture | null;
}

export type Room = HostRoom | GuestRoom | null;

export type Action =
  | { type: "opened"; name: string; invite: string; rules: Rules }
  | { type: "configured"; rules: Rules }
  | { type: "joining" }
  | { type: "shared"; source: SourceItem | null }
  | { type: "invite"; invite: string }
  | { type: "answered"; id: number }
  | { type: "closed" }
  | Notice;

export const isLocked = (reason: EndReason) => reason === "passwordRequired" || reason === "wrongPassword";

export function reduce(room: Room, action: Action): Room {
  switch (action.type) {
    case "opened":
      return {
        role: "host",
        name: action.name,
        invite: action.invite,
        rules: action.rules,
        // O primeiro aviso pode chegar antes da resposta do comando.
        reachability: room?.role === "host" ? room.reachability : "connecting",
        people: [],
        requests: [],
        sharing: null,
        soundFailed: false,
      };
    case "joining":
      return { role: "guest", name: null, phase: "connecting", wrongPassword: false, picture: null };
    case "ended":
      if (room?.role === "guest" && isLocked(action.reason)) {
        return { ...room, phase: "locked", wrongPassword: action.reason === "wrongPassword", picture: null };
      }
      return null;
    case "closed":
      return null;
  }
  if (room?.role === "host") return reduceHost(room, action);
  if (room?.role === "guest") return reduceGuest(room, action);
  return room;
}

function reduceHost(room: HostRoom, action: Action): HostRoom {
  switch (action.type) {
    case "reachability":
      return { ...room, reachability: action.state };
    case "invite":
      return { ...room, invite: action.invite };
    case "configured":
      return { ...room, rules: action.rules };
    case "shared":
      return { ...room, sharing: action.source, soundFailed: false };
    case "shareEnded":
      return { ...room, sharing: null };
    case "requested": {
      const { id, peer, name, hasInvite } = action;
      // Quem tenta de novo substitui o próprio pedido anterior.
      const others = room.requests.filter((r) => r.peer !== peer);
      return { ...room, requests: [...others, { id, peer, name, hasInvite }] };
    }
    case "answered":
      return { ...room, requests: room.requests.filter((r) => r.id !== action.id) };
    case "joined": {
      const others = room.people.filter((p) => p.peer !== action.peer);
      const person = { peer: action.peer, name: action.name, fps: 0, stats: null };
      return { ...room, people: [...others, person] };
    }
    case "left":
      return { ...room, people: room.people.filter((p) => p.peer !== action.peer) };
    case "sending":
      return {
        ...room,
        soundFailed: action.soundFailed,
        people: room.people.map((p) =>
          p.peer === action.peer ? { ...p, fps: action.fps, stats: action.stats } : p,
        ),
      };
    default:
      return room;
  }
}

function reduceGuest(room: GuestRoom, action: Action): GuestRoom {
  switch (action.type) {
    case "waitingApproval":
      return { ...room, phase: "approval" };
    case "entered":
      return { ...room, phase: "inside", name: action.room };
    case "reconnecting":
      return { ...room, phase: "reconnecting", picture: null };
    case "watching": {
      const { width, height, fps, latencyMs, soundFailed, stats } = action;
      return { ...room, picture: fps > 0 ? { width, height, fps, latencyMs, soundFailed, stats } : null };
    }
    default:
      return room;
  }
}
