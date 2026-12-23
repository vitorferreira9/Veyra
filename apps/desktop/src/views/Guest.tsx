import { listen } from "@tauri-apps/api/event";
import { LogOut, Maximize, Minimize, Volume2, VolumeX } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { api } from "../api";
import { Button, IconButton } from "../components/ui";
import type { GuestRoom } from "../room";

const BAR_TIME = 2500;

export function Guest({
  room,
  fullscreen,
  onFullscreen,
  volume,
  onVolume,
  leave,
  fail,
}: {
  room: GuestRoom;
  fullscreen: boolean;
  onFullscreen: (fullscreen: boolean) => void;
  volume: number;
  onVolume: (volume: number) => void;
  leave: () => void;
  fail: (error: unknown) => void;
}) {
  const stage = useRef<HTMLDivElement>(null);
  const [barVisible, setBarVisible] = useState(true);
  const { picture } = room;
  // As medidas mudam a cada segundo. Os efeitos só dependem de haver imagem.
  const hasPicture = picture !== null;

  const change = useCallback(
    (next: boolean) => {
      api.setFullscreen(next).then(() => onFullscreen(next), fail);
    },
    [onFullscreen, fail],
  );

  // O vídeo é uma janela nativa. Ela acompanha a posição deste elemento.
  useLayoutEffect(() => {
    const element = stage.current;
    if (!element) return;
    const place = () => {
      const box = element.getBoundingClientRect();
      const scale = window.devicePixelRatio;
      const area = {
        x: box.x * scale,
        y: box.y * scale,
        width: box.width * scale,
        height: box.height * scale,
      };
      api.placeVideo(area).catch(fail);
    };
    const observer = new ResizeObserver(place);
    observer.observe(element);
    observer.observe(document.body);
    place();
    return () => {
      observer.disconnect();
      api.placeVideo(null).catch(fail);
    };
  }, [fail]);

  // Sair da sala ou perder a imagem não pode deixar a pessoa presa em tela cheia.
  useEffect(() => {
    if (fullscreen && !hasPicture) change(false);
  }, [fullscreen, hasPicture, change]);
  useEffect(
    () => () => {
      onFullscreen(false);
      void api.setFullscreen(false);
    },
    [onFullscreen],
  );

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const show = () => {
      setBarVisible(true);
      clearTimeout(timer);
      timer = setTimeout(() => setBarVisible(false), BAR_TIME);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "F11" || (event.key === "Escape" && fullscreen)) {
        event.preventDefault();
        change(!fullscreen && hasPicture);
      }
    };
    const mouse = listen<"moved" | "doubleClicked">("video-mouse", ({ payload }) => {
      if (payload === "doubleClicked") change(!fullscreen);
      else show();
    });
    show();
    window.addEventListener("mousemove", show);
    window.addEventListener("keydown", onKey);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("mousemove", show);
      window.removeEventListener("keydown", onKey);
      void mouse.then((stop) => stop());
    };
  }, [fullscreen, hasPicture, change]);

  return (
    <main className="flex min-w-0 flex-1 flex-col">
      <div ref={stage} className="flex min-h-0 flex-1 flex-col items-center justify-center bg-sunken p-8 text-center">
        {!hasPicture && <Waiting room={room} />}
      </div>
      {(!fullscreen || barVisible) && (
        <footer className="flex h-15 shrink-0 items-center gap-3 border-t border-line px-5">
          <div className="min-w-0 flex-1">
            <p className="truncate font-semibold">{room.name ?? "Entrando"}</p>
            {picture && (
              <p className="truncate text-xs text-muted tabular-nums">
                {picture.width}×{picture.height}, {Math.round(picture.fps)} FPS, {picture.stats.mbps.toFixed(1)} Mbps
                {picture.latencyMs != null && `, atraso de ${Math.round(picture.latencyMs)} ms`}
              </p>
            )}
          </div>
          {picture?.soundFailed && (
            <p className="text-xs text-warning">Sem saída de som neste computador</p>
          )}
          <VolumeControl
            volume={volume}
            onChange={(next) => {
              onVolume(next);
              api.setVolume(next).catch(fail);
            }}
          />
          <Button disabled={!picture} onClick={() => change(!fullscreen)}>
            {fullscreen ? <Minimize /> : <Maximize />}
            {fullscreen ? "Sair da tela cheia" : "Tela cheia"}
          </Button>
          <Button tone="danger" onClick={leave}>
            <LogOut /> {room.phase === "inside" ? "Sair da sala" : "Cancelar"}
          </Button>
        </footer>
      )}
    </main>
  );
}

function VolumeControl({ volume, onChange }: { volume: number; onChange: (volume: number) => void }) {
  // Onde voltar ao reativar o som.
  const audible = useRef(volume || 1);
  const change = (next: number) => {
    if (next > 0) audible.current = next;
    onChange(next);
  };
  const muted = volume === 0;
  return (
    <div className="flex items-center gap-1.5">
      <IconButton
        label={muted ? "Ativar o som" : "Silenciar"}
        className={muted ? "text-warning" : ""}
        onClick={() => change(muted ? audible.current : 0)}
      >
        {muted ? <VolumeX /> : <Volume2 />}
      </IconButton>
      <input
        type="range"
        aria-label="Volume"
        title="Volume"
        className="w-24 accent-leaf"
        min={0}
        max={100}
        step={5}
        value={Math.round(volume * 100)}
        onChange={(event) => change(Number(event.target.value) / 100)}
      />
    </div>
  );
}

function Waiting({ room }: { room: GuestRoom }) {
  const messages: Partial<Record<GuestRoom["phase"], [string, string]>> = {
    connecting: ["Procurando a sala", "Entre redes diferentes, isso pode levar uns 15 segundos."],
    approval: ["Esperando o anfitrião aceitar", "Ele recebeu o seu pedido."],
    inside: ["Você está na sala", "O vídeo aparece aqui quando o anfitrião compartilhar a tela."],
    reconnecting: ["A conexão caiu", "Tentando voltar para a sala."],
  };
  const [title, detail] = messages[room.phase] ?? ["", ""];
  return (
    <div role="status">
      <p className="wide text-2xl">{title}</p>
      <p className="mt-2 text-muted">{detail}</p>
    </div>
  );
}
