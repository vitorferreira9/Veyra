import { AppWindow, Monitor, RefreshCw, SlidersHorizontal } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import type { Quality, SourceItem } from "../api";
import { Button, Check, IconButton, Select } from "../components/ui";

const resolutions = [
  ["P480", "480p"],
  ["P720", "720p"],
  ["P900", "900p"],
  ["P1080", "1080p"],
  ["P1440", "1440p"],
  ["P2160", "4K"],
] as const;
const rates = [
  [15, "15 FPS"],
  [30, "30 FPS"],
  [45, "45 FPS"],
  [60, "60 FPS"],
] as const;
const profiles = [
  ["Quality", "Mais qualidade"],
  ["Balanced", "Equilibrado"],
  ["Saver", "Menos internet"],
] as const;

export function SourcePicker({
  quality,
  onQuality,
  choose,
  cancel,
  heard,
  chooseSound,
  fail,
}: {
  quality: Quality;
  onQuality: (quality: Quality) => void;
  choose: (source: SourceItem) => void;
  cancel?: () => void;
  /** O que se ouve com uma tela inteira. */
  heard: string;
  chooseSound: () => void;
  fail: (error: unknown) => void;
}) {
  const [sources, setSources] = useState<SourceItem[] | null>(null);
  const refresh = useCallback(() => {
    api.listSources().then(setSources).catch(fail);
  }, [fail]);

  useEffect(() => {
    refresh();
    // Volta de outra janela: a lista pode ter mudado.
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh]);

  return (
    <section className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-2 px-6 pt-5 pb-3">
        <h2 className="wide flex-1 text-xl">Clique no que quer mostrar</h2>
        <IconButton label="Atualizar lista" onClick={refresh}>
          <RefreshCw />
        </IconButton>
        {cancel && <Button onClick={cancel}>Cancelar</Button>}
      </div>
      <ul className="grid min-h-0 flex-1 auto-rows-min grid-cols-[repeat(auto-fill,minmax(190px,1fr))] gap-x-4 gap-y-5 overflow-y-auto px-6 pt-1 pb-5">
        {sources?.map((source) => {
          const Icon = source.kind === "monitor" ? Monitor : AppWindow;
          return (
            <li key={`${source.id}-${source.name}`}>
              <button type="button" onClick={() => choose(source)} className="group w-full rounded-md text-left">
                <span className="flex aspect-video items-center justify-center overflow-hidden rounded-md bg-sunken ring-line group-hover:ring-2 group-hover:ring-leaf">
                  {source.thumbnail ? (
                    <img src={source.thumbnail} alt="" className="size-full object-contain" />
                  ) : (
                    <Icon className="size-8 text-muted" aria-hidden />
                  )}
                </span>
                <span className="mt-2 flex items-center gap-2">
                  <Icon className="size-4 shrink-0 text-muted" aria-hidden />
                  <span className="truncate">{source.name}</span>
                </span>
              </button>
            </li>
          );
        })}
      </ul>
      <div className="flex flex-wrap items-center gap-2 border-t border-line px-6 py-3">
        <Select
          label="Resolução máxima"
          value={quality.resolution}
          options={resolutions}
          onChange={(resolution) => onQuality({ ...quality, resolution })}
        />
        <Select
          label="Quadros por segundo"
          value={quality.fps}
          options={rates}
          onChange={(fps) => onQuality({ ...quality, fps })}
        />
        <Select
          label="Uso de internet"
          value={quality.profile}
          options={profiles}
          onChange={(profile) => onQuality({ ...quality, profile })}
        />
        <div className="ml-2">
          <Check checked={quality.cursor} onChange={(cursor) => onQuality({ ...quality, cursor })}>
            Mostrar o cursor
          </Check>
        </div>
        <div className="ml-2" title={`Tela: ${heard}. Janela: só o som daquele programa.`}>
          <Check checked={quality.sound} onChange={(sound) => onQuality({ ...quality, sound })}>
            Compartilhar o som
          </Check>
        </div>
        {quality.sound && (
          <Button onClick={chooseSound} title={`Com uma tela inteira: ${heard}`}>
            <SlidersHorizontal /> Escolher programas
          </Button>
        )}
      </div>
    </section>
  );
}
