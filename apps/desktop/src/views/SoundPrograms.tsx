import { Volume2 } from "lucide-react";
import { useEffect, useState } from "react";
import { api } from "../api";
import type { Program, SoundChoice } from "../api";
import { Button, Check, Page } from "../components/ui";

const REFRESH = 2000;

/** Cada mudança vale na hora, também para quem já está ouvindo. */
export function SoundPrograms({
  choice,
  onChoice,
  close,
  fail,
}: {
  choice: SoundChoice;
  onChoice: (choice: SoundChoice) => void;
  close: () => void;
  fail: (error: unknown) => void;
}) {
  const [open, setOpen] = useState<(Program & { playing: boolean })[] | null>(null);

  useEffect(() => {
    let active = true;
    const refresh = () =>
      api.listPrograms().then(
        (programs) => active && setOpen(programs),
        (error) => {
          clearInterval(timer);
          if (active) fail(error);
        },
      );
    const timer = setInterval(refresh, REFRESH);
    void refresh();
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [fail]);

  const save = (next: SoundChoice) => {
    api.setSoundChoice(next).then(() => onChoice(next), fail);
  };
  const isChosen = (id: string) => choice.programs.some((p) => p.id === id);
  const closed = choice.programs
    .filter((p) => !open?.some((o) => o.id === p.id))
    .map((p) => ({ ...p, playing: false }));
  const toggle = ({ id, name }: Program, chosen: boolean) => {
    const others = choice.programs.filter((p) => p.id !== id);
    save({ ...choice, programs: chosen ? [...others, { id, name }] : others });
  };

  return (
    <Page title="Som da tela">
      <fieldset className="flex flex-col gap-3">
        <legend className="mb-3 text-muted">
          O que as pessoas ouvem quando você compartilha uma tela inteira. Ao compartilhar uma janela, elas ouvem só
          aquele programa.
        </legend>
        <label className="flex w-fit cursor-pointer items-center gap-2">
          <input
            type="radio"
            name="sound"
            className="size-4 accent-leaf"
            checked={!choice.limited}
            onChange={() => save({ ...choice, limited: false })}
          />
          Todo o computador
        </label>
        <label className="flex w-fit cursor-pointer items-center gap-2">
          <input
            type="radio"
            name="sound"
            className="size-4 accent-leaf"
            checked={choice.limited}
            onChange={() => save({ ...choice, limited: true })}
          />
          Só os programas marcados
        </label>
      </fieldset>

      {choice.limited && (
        <section className="mt-6" aria-label="Programas">
          {open && open.length + closed.length === 0 && (
            <p className="text-muted">Nenhum programa com som agora. Abra um e ele aparece aqui.</p>
          )}
          <ul className="divide-y divide-line border-y border-line empty:hidden">
            {[...(open ?? []), ...(open ? closed : [])].map((program) => (
              <li key={program.id} className="flex items-center gap-3 py-2.5">
                <div className="min-w-0 flex-1">
                  <Check checked={isChosen(program.id)} onChange={(chosen) => toggle(program, chosen)}>
                    {program.name}
                  </Check>
                </div>
                {program.playing ? (
                  <span className="flex items-center gap-1.5 text-leaf">
                    <Volume2 className="size-4" aria-hidden /> Em uso
                  </span>
                ) : (
                  !open?.some((o) => o.id === program.id) && <span className="text-muted">Fechado</span>
                )}
              </li>
            ))}
          </ul>
          <p className="mt-3 text-muted">
            Um programa marcado volta a ser ouvido quando for reaberto. Os que não estão marcados ficam de fora.
          </p>
        </section>
      )}

      <Button tone="primary" className="mt-7" onClick={close}>
        Pronto
      </Button>
    </Page>
  );
}
