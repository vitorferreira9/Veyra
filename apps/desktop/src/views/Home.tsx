import { ArrowRight, SlidersHorizontal, Users } from "lucide-react";
import { useState } from "react";
import { openRules } from "../api";
import type { Neighbor, Rules } from "../api";
import { RulesForm } from "../components/RulesForm";
import { Button, Page } from "../components/ui";

export function Home({
  neighbors,
  create,
  join,
  joinNeighbor,
}: {
  neighbors: Neighbor[];
  create: (rules: Rules) => Promise<void>;
  join: (code: string) => Promise<void>;
  joinNeighbor: (id: string) => Promise<void>;
}) {
  const [code, setCode] = useState("");
  const [creating, setCreating] = useState(false);
  const [customizing, setCustomizing] = useState(false);

  if (customizing) {
    return (
      <Page title="Sala com senha ou limite">
        <RulesForm initial={openRules} action="Criar sala" submit={create} cancel={() => setCustomizing(false)} />
      </Page>
    );
  }

  return (
    <main className="relative min-w-0 flex-1 overflow-hidden">
      <button
        type="button"
        disabled={creating}
        onClick={() => {
          setCreating(true);
          void create(openRules).finally(() => setCreating(false));
        }}
        className="half-create absolute inset-0 flex flex-col items-start justify-end p-12 text-left text-ink"
      >
        <span className="wide text-5xl leading-none">Criar sala</span>
        <span className="mt-4 max-w-60 text-base">
          {creating ? "Abrindo a sala…" : "O convite é copiado sozinho. Depois é só escolher a tela."}
        </span>
        <ArrowRight className="cut-arrow mt-6 size-9" strokeWidth={2.5} aria-hidden />
      </button>
      <button
        type="button"
        disabled={creating}
        onClick={() => setCustomizing(true)}
        className="absolute top-12 left-12 flex h-9 items-center gap-2 rounded-md bg-ink/85 px-3.5 font-semibold text-text transition-colors hover:bg-ink"
      >
        <SlidersHorizontal className="size-4" aria-hidden /> Criar com senha ou limite
      </button>

      <div className="half-join pointer-events-none absolute inset-0 bg-raised">
        <div className="pointer-events-auto absolute inset-y-0 right-0 flex w-[38%] min-w-72 flex-col justify-end gap-3 p-12 pl-0">
          {neighbors.length > 0 && (
            <section className="mb-auto min-h-0 overflow-y-auto pl-4" aria-label="Salas na sua rede">
              <h2 className="mb-2 font-semibold">Salas na sua rede</h2>
              <ul className="flex flex-col gap-1">
                {neighbors.map((room) => (
                  <li key={room.id}>
                    <button
                      type="button"
                      onClick={() => void joinNeighbor(room.id)}
                      className="flex w-full items-center gap-3 rounded-md bg-graphite px-3 py-2.5 text-left transition-colors hover:bg-line"
                    >
                      <Users className="size-4 shrink-0 text-leaf" aria-hidden />
                      <span className="truncate">{room.name}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          )}
          <h2 className="wide text-3xl leading-tight">Entrar com convite</h2>
          <form
            className="flex flex-col gap-3"
            onSubmit={(event) => {
              event.preventDefault();
              void join(code.trim());
            }}
          >
            <input
              aria-label="Convite"
              placeholder="Cole o convite aqui"
              spellCheck={false}
              value={code}
              onChange={(event) => setCode(event.target.value)}
              className="h-11 w-full rounded-md border border-line bg-graphite px-3.5 select-text placeholder:text-muted"
            />
            <Button type="submit" tone="primary" className="h-11 self-start px-6" disabled={!code.trim()}>
              Entrar
            </Button>
          </form>
        </div>
      </div>
    </main>
  );
}
