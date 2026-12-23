import { listen } from "@tauri-apps/api/event";
import { House, MonitorSmartphone, Settings as SettingsIcon, X } from "lucide-react";
import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import { api, describe } from "./api";
import type { Destination, EndReason, Neighbor, Notice, Quality, Rules, SoundChoice, Update } from "./api";
import { Logo } from "./components/Logo";
import { Button, IconButton } from "./components/ui";
import { isLocked, reduce } from "./room";
import { Devices } from "./views/Devices";
import { Guest } from "./views/Guest";
import { Home } from "./views/Home";
import { Host } from "./views/Host";
import { Locked } from "./views/Locked";
import { Settings } from "./views/Settings";

type View = "home" | "devices" | "settings";
type Message = { text: string; tone: "info" | "error" };

const endings: Record<EndReason, string | null> = {
  byUser: null,
  roomEnded: "O anfitrião fechou a sala.",
  removed: "O anfitrião tirou você da sala.",
  replaced: "Você entrou nesta sala por outra janela.",
  passwordRequired: null,
  wrongPassword: null,
  failed: "Não foi possível entrar na sala.",
};

export function App() {
  const [room, dispatch] = useReducer(reduce, null);
  const [view, setView] = useState<View>("home");
  const [name, setName] = useState("");
  const [quality, setQuality] = useState<Quality | null>(null);
  const [soundChoice, setSoundChoice] = useState<SoundChoice>({ limited: false, programs: [] });
  const [volume, setVolume] = useState(1);
  const [version, setVersion] = useState("");
  const [update, setUpdate] = useState<Update>({ type: "idle" });
  const [autoUpdate, setAutoUpdate] = useState(true);
  /** Versão que a pessoa deixou para depois. */
  const [postponed, setPostponed] = useState<string | null>(null);
  const [neighbors, setNeighbors] = useState<Neighbor[]>([]);
  const [message, setMessage] = useState<Message | null>(null);
  const [fullscreen, setFullscreen] = useState(false);
  // Para tentar de novo quando a sala pedir a senha.
  const destination = useRef<Destination | null>(null);

  const fail = useCallback((error: unknown) => setMessage({ text: describe(error), tone: "error" }), []);
  const inform = useCallback((text: string) => setMessage({ text, tone: "info" }), []);

  useEffect(() => {
    const subscriptions = [
      listen<Notice>("room", ({ payload }) => {
        dispatch(payload);
        if (payload.type === "ended" && !isLocked(payload.reason)) {
          setView("home");
          const text = payload.error ? describe(payload.error) : endings[payload.reason];
          if (text) setMessage({ text, tone: payload.error ? "error" : "info" });
        }
        if (payload.type === "shareEnded") {
          setMessage(
            payload.error
              ? { text: describe(payload.error), tone: "error" }
              : { text: "A janela compartilhada foi fechada.", tone: "info" },
          );
        }
      }),
      listen<Update>("update", ({ payload }) => setUpdate(payload)),
      listen<Neighbor[]>("neighbors", ({ payload }) => setNeighbors(payload)),
    ];
    api
      .startup()
      .then((startup) => {
        setName(startup.name);
        setQuality(startup.quality);
        setVolume(startup.volume);
        setSoundChoice(startup.soundChoice);
        setVersion(startup.version);
        setUpdate(startup.update);
        setAutoUpdate(startup.autoUpdate);
        setNeighbors(startup.neighbors);
      })
      .catch(fail);
    return () => subscriptions.forEach((s) => void s.then((stop) => stop()));
  }, [fail]);

  // Avisos somem sozinhos. Erros ficam até a pessoa fechar.
  useEffect(() => {
    if (message?.tone !== "info") return;
    const timer = setTimeout(() => setMessage(null), 5000);
    return () => clearTimeout(timer);
  }, [message]);

  const create = async (rules: Rules) => {
    setMessage(null);
    const opened = await api.createRoom(rules);
    dispatch({ type: "opened", ...opened, rules });
    await navigator.clipboard.writeText(opened.invite).then(
      () => inform("Convite copiado. Envie para quem vai assistir."),
      () => undefined, // o botão de copiar continua na tela
    );
  };

  const join = async (to: Destination, password: string | null = null) => {
    destination.current = to;
    setMessage(null);
    dispatch({ type: "joining" });
    try {
      await api.joinRoom(to, password);
    } catch (error) {
      dispatch({ type: "closed" });
      fail(error);
    }
  };

  const leave = () => {
    dispatch({ type: "closed" });
    setView("home");
    api.leaveRoom().catch(fail);
  };

  const install = () => void api.installUpdate().catch(fail);

  const main = () => {
    if (view === "devices") return <Devices fail={fail} />;
    if (view === "settings") {
      return (
        <Settings
          name={name}
          onName={setName}
          version={version}
          update={update}
          autoUpdate={autoUpdate}
          onAutoUpdate={setAutoUpdate}
          inRoom={room !== null}
          install={install}
          fail={fail}
        />
      );
    }
    if (room?.role === "host" && quality) {
      return (
        <Host
          room={room}
          quality={quality}
          onQuality={setQuality}
          soundChoice={soundChoice}
          onSoundChoice={setSoundChoice}
          dispatch={dispatch}
          leave={leave}
          inform={inform}
          fail={fail}
        />
      );
    }
    if (room?.role === "guest" && room.phase === "locked") {
      return (
        <Locked
          wrong={room.wrongPassword}
          enter={(password) => void (destination.current && join(destination.current, password))}
          leave={leave}
        />
      );
    }
    if (room?.role === "guest") {
      return (
        <Guest
          room={room}
          fullscreen={fullscreen}
          onFullscreen={setFullscreen}
          volume={volume}
          onVolume={setVolume}
          leave={leave}
          fail={fail}
        />
      );
    }
    return (
      <Home
        neighbors={neighbors}
        create={(rules) => create(rules).catch(fail)}
        join={(invite) => join({ invite })}
        joinNeighbor={(neighbor) => join({ neighbor })}
      />
    );
  };

  const items = [
    ["home", room ? "Sala" : "Início", House],
    ["devices", "Dispositivos", MonitorSmartphone],
    ["settings", "Ajustes", SettingsIcon],
  ] as const;

  return (
    <div className="flex h-full">
      {!fullscreen && (
        <nav className="flex w-16 shrink-0 flex-col items-center gap-1.5 bg-sunken py-4" aria-label="Principal">
          <Logo className="mb-5 w-9" />
          {items.map(([id, label, Icon]) => (
            <button
              key={id}
              type="button"
              title={label}
              aria-label={label}
              aria-current={view === id ? "page" : undefined}
              onClick={() => setView(id)}
              className="flex size-11 items-center justify-center rounded-md text-muted transition-colors hover:text-text aria-[current]:bg-raised aria-[current]:text-leaf"
            >
              <Icon className="size-5" />
            </button>
          ))}
        </nav>
      )}
      <div className="flex min-w-0 flex-1 flex-col">
        {message && !fullscreen && (
          <div
            role={message.tone === "error" ? "alert" : "status"}
            className={`flex shrink-0 items-center gap-3 border-b border-line bg-raised py-1.5 pr-2 pl-5 ${message.tone === "error" ? "text-danger" : ""}`}
          >
            <p className="min-w-0 flex-1 select-text">{message.text}</p>
            <IconButton label="Fechar aviso" onClick={() => setMessage(null)}>
              <X />
            </IconButton>
          </div>
        )}
        {update.type === "ready" && !room && view === "home" && postponed !== update.version && (
          <div role="status" className="flex shrink-0 items-center gap-3 border-b border-line bg-raised py-1.5 pr-2 pl-5">
            <p className="min-w-0 flex-1">O Veyra {update.version} está pronto. Atualizar leva alguns segundos.</p>
            <Button tone="primary" onClick={install}>
              Atualizar agora
            </Button>
            <IconButton label="Deixar para depois" onClick={() => setPostponed(update.version)}>
              <X />
            </IconButton>
          </div>
        )}
        <div className="flex min-h-0 flex-1">{main()}</div>
      </div>
    </div>
  );
}
