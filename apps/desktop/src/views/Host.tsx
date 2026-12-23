import { Copy, LogOut, RefreshCw, SlidersHorizontal, UserMinus, Volume2, VolumeX } from "lucide-react";
import { useState } from "react";
import type { Dispatch } from "react";
import { api } from "../api";
import type { Quality, Reachability, Rules, SoundChoice, SourceItem } from "../api";
import { RulesForm } from "../components/RulesForm";
import { Button, Check, IconButton, Page } from "../components/ui";
import type { Action, HostRoom, Person, Request } from "../room";
import { SoundPrograms } from "./SoundPrograms";
import { SourcePicker } from "./SourcePicker";

const reachabilityText: Record<Reachability, readonly [string, string]> = {
  lanOnly: ["Só na sua rede", "text-warning"],
  connecting: ["Preparando acesso pela internet…", "text-muted"],
  ready: ["Pronta para receber pessoas de qualquer rede", "text-leaf"],
  limited: ["Seu roteador pode impedir algumas pessoas de entrar", "text-warning"],
  offline: ["Sem internet: só quem está na sua rede consegue entrar", "text-warning"],
};

function describeRules({ password, approval, capacity, visible }: Rules): string {
  const entry = !password ? "Você aprova cada pessoa nova" : approval ? "Com senha e sua aprovação" : "Quem sabe a senha entra";
  const limit = capacity === null ? "sem limite de pessoas" : capacity === 1 ? "só 1 pessoa" : `até ${capacity} pessoas`;
  return `${entry}, ${limit}${visible ? "" : ", fora da lista da rede"}.`;
}

const list = new Intl.ListFormat("pt-BR");

function describeSound({ limited, programs }: SoundChoice): string {
  if (!limited) return "todo o som do computador, inclusive chamadas";
  if (programs.length === 0) return "nada: nenhum programa foi marcado";
  const names = programs.slice(0, 3).map((p) => p.name);
  const more = programs.length - names.length;
  return `só ${list.format(more > 0 ? [...names, `mais ${more}`] : names)}`;
}

export function Host({
  room,
  quality,
  onQuality,
  soundChoice,
  onSoundChoice,
  dispatch,
  leave,
  inform,
  fail,
}: {
  room: HostRoom;
  quality: Quality;
  onQuality: (quality: Quality) => void;
  soundChoice: SoundChoice;
  onSoundChoice: (choice: SoundChoice) => void;
  dispatch: Dispatch<Action>;
  leave: () => void;
  inform: (text: string) => void;
  fail: (error: unknown) => void;
}) {
  const [choosing, setChoosing] = useState(false);
  const [editing, setEditing] = useState(false);
  const [choosingSound, setChoosingSound] = useState(false);
  const [status, tone] = reachabilityText[room.reachability];

  const copy = (invite: string, done: string) =>
    navigator.clipboard.writeText(invite).then(() => inform(done), fail);

  const share = (source: SourceItem) => {
    api
      .share(source.id, quality)
      .then(() => {
        dispatch({ type: "shared", source });
        setChoosing(false);
      })
      .catch(fail);
  };

  const stop = () => {
    api.stopSharing().then(() => dispatch({ type: "shared", source: null }), fail);
  };

  if (choosingSound) {
    return (
      <SoundPrograms
        choice={soundChoice}
        onChoice={onSoundChoice}
        close={() => setChoosingSound(false)}
        fail={fail}
      />
    );
  }

  if (editing) {
    return (
      <Page title="Regras da sala">
        <RulesForm
          initial={room.rules}
          action="Salvar regras"
          cancel={() => setEditing(false)}
          submit={(rules) =>
            api.configureRoom(rules).then(() => {
              dispatch({ type: "configured", rules });
              setEditing(false);
              inform("Regras salvas. Quem já está na sala continua.");
            }, fail)
          }
        />
      </Page>
    );
  }

  return (
    <>
      <main className="flex min-w-0 flex-1 flex-col">
        <header className="flex items-center gap-4 border-b border-line px-6 py-3.5">
          <div className="min-w-0 flex-1">
            <h1 className="wide truncate text-lg">{room.name}</h1>
            <p className={`truncate ${tone}`}>{status}</p>
          </div>
          <Button tone="danger" onClick={leave}>
            <LogOut /> Fechar sala
          </Button>
        </header>
        {room.sharing && !choosing ? (
          <Sharing
            source={room.sharing}
            audience={room.people.length}
            sound={quality.sound}
            soundFailed={room.soundFailed}
            heard={describeSound(soundChoice)}
            chooseSound={() => setChoosingSound(true)}
            onSound={(sound) => {
              api.setSound(sound).then(() => onQuality({ ...quality, sound }), fail);
            }}
            change={() => setChoosing(true)}
            stop={stop}
          />
        ) : (
          <SourcePicker
            quality={quality}
            onQuality={onQuality}
            choose={share}
            cancel={room.sharing ? () => setChoosing(false) : undefined}
            heard={describeSound(soundChoice)}
            chooseSound={() => setChoosingSound(true)}
            fail={fail}
          />
        )}
      </main>

      <aside className="flex w-72 shrink-0 flex-col gap-6 overflow-y-auto border-l border-line bg-sunken p-5">
        <section>
          <h2 className="mb-2 font-semibold">Convidar</h2>
          <div className="flex gap-2">
            <Button
              tone="primary"
              className="flex-1"
              onClick={() => void copy(room.invite, "Convite copiado. Envie para quem vai assistir.")}
            >
              <Copy /> Copiar convite
            </Button>
            <IconButton
              label="Trocar convite: os anteriores deixam de valer"
              className="size-9 bg-raised"
              onClick={() => {
                api
                  .renewInvite()
                  .then((invite) => {
                    dispatch({ type: "invite", invite });
                    return copy(invite, "Convite novo copiado. Os anteriores não valem mais.");
                  })
                  .catch(fail);
              }}
            >
              <RefreshCw />
            </IconButton>
          </div>
          {room.rules.password && <p className="mt-2 text-muted">Envie a senha separada do convite.</p>}
        </section>

        {room.requests.map((request) => (
          <Ask
            key={request.id}
            request={request}
            answer={(accept, remember) => {
              dispatch({ type: "answered", id: request.id });
              api.answerRequest(request.id, accept, remember).catch(fail);
            }}
          />
        ))}

        <section>
          <h2 className="mb-2 font-semibold tabular-nums">
            Na sala
            {room.people.length > 0 &&
              ` (${room.people.length}${room.rules.capacity === null ? "" : ` de ${room.rules.capacity}`})`}
          </h2>
          {room.people.length === 0 ? (
            <p className="text-muted">Ninguém ainda. Envie o convite para alguém.</p>
          ) : (
            <ul className="flex flex-col gap-1">
              {room.people.map((person) => (
                <PersonRow
                  key={person.peer}
                  person={person}
                  remove={() => api.removeParticipant(person.peer).catch(fail)}
                />
              ))}
            </ul>
          )}
        </section>

        <section>
          <h2 className="mb-1 font-semibold">Regras</h2>
          <p className="mb-3 text-muted">{describeRules(room.rules)}</p>
          <Button className="w-full" onClick={() => setEditing(true)}>
            <SlidersHorizontal /> Mudar regras
          </Button>
        </section>
      </aside>
    </>
  );
}

function Sharing({
  source,
  audience,
  sound,
  soundFailed,
  heard,
  chooseSound,
  onSound,
  change,
  stop,
}: {
  source: SourceItem;
  audience: number;
  sound: boolean;
  soundFailed: boolean;
  heard: string;
  chooseSound: () => void;
  onSound: (sound: boolean) => void;
  change: () => void;
  stop: () => void;
}) {
  const watching = audience === 1 ? "1 pessoa assistindo" : `${audience} pessoas assistindo`;
  const screen = source.kind === "monitor";
  return (
    <section className="flex min-h-0 flex-1 flex-col items-center justify-center gap-5 p-8">
      {source.thumbnail && (
        <img
          src={source.thumbnail}
          alt=""
          className="max-h-[45%] w-full max-w-md rounded-md object-contain ring-2 ring-leaf"
        />
      )}
      <div className="max-w-full text-center">
        <h2 className="wide truncate text-xl">Compartilhando {source.name}</h2>
        <p className="mt-1 text-muted">{audience === 0 ? "Ninguém assistindo ainda" : watching}</p>
        <p className={`mt-1 ${sound && soundFailed ? "text-warning" : "text-muted"}`}>
          {!sound
            ? "Sem som"
            : soundFailed
              ? "O Windows não permitiu capturar o som. O vídeo continua."
              : `Quem assiste ouve ${screen ? heard : "só o som deste programa"}`}
        </p>
      </div>
      <div className="flex flex-wrap justify-center gap-2">
        <Button aria-pressed={sound} onClick={() => onSound(!sound)}>
          {sound ? <Volume2 /> : <VolumeX />}
          {sound ? "Desligar o som" : "Ligar o som"}
        </Button>
        {sound && screen && (
          <Button onClick={chooseSound}>
            <SlidersHorizontal /> Escolher programas
          </Button>
        )}
        <Button onClick={change}>Trocar tela</Button>
        <Button tone="danger" onClick={stop}>
          Parar de compartilhar
        </Button>
      </div>
    </section>
  );
}

function Ask({
  request,
  answer,
}: {
  request: Request;
  answer: (accept: boolean, remember: boolean) => void;
}) {
  const [remember, setRemember] = useState(false);
  return (
    <section role="alert" className="flex flex-col gap-3 rounded-md bg-raised p-4 ring-1 ring-leaf">
      <p>
        <strong className="break-words">{request.name}</strong> quer entrar
        {request.hasInvite ? "." : " sem convite, pela sua rede."}
      </p>
      <Check checked={remember} onChange={setRemember}>
        Lembrar minha resposta
      </Check>
      <div className="flex gap-2">
        <Button tone="primary" className="flex-1" onClick={() => answer(true, remember)}>
          Aceitar
        </Button>
        <Button className="flex-1 bg-graphite" onClick={() => answer(false, remember)}>
          Recusar
        </Button>
      </div>
    </section>
  );
}

function PersonRow({ person, remove }: { person: Person; remove: () => void }) {
  const { stats, fps } = person;
  const detail = [
    stats?.path === "lan" ? "Rede local" : stats?.path === "internet" ? "Internet" : null,
    fps > 0 ? `${Math.round(fps)} FPS` : null,
    stats?.rttMs != null ? `${Math.max(1, Math.round(stats.rttMs))} ms` : null,
  ].filter(Boolean);
  return (
    <li className="flex items-center gap-2 rounded-md bg-raised py-2 pr-1.5 pl-3">
      <div className="min-w-0 flex-1">
        <p className="truncate font-semibold">{person.name}</p>
        <p className="truncate text-xs text-muted tabular-nums">{detail.join(", ") || "Conectando…"}</p>
      </div>
      <IconButton label={`Tirar ${person.name} da sala`} onClick={remove}>
        <UserMinus />
      </IconButton>
    </li>
  );
}
