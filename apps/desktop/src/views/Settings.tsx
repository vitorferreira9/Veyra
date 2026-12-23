import { useState } from "react";
import { api } from "../api";
import type { Update } from "../api";
import { Button, Check, Page } from "../components/ui";

function describeUpdate(update: Update): string | null {
  switch (update.type) {
    case "unavailable":
      return "Esta cópia não foi instalada, então não se atualiza sozinha.";
    case "checking":
      return "Procurando…";
    case "current":
      return "Você já tem a versão mais nova.";
    case "downloading":
      return `Baixando a versão ${update.version}: ${update.percent}%`;
    case "ready":
      return `A versão ${update.version} está pronta para instalar.`;
    case "failed":
      return `Não foi possível procurar atualizações. ${update.error}`;
    default:
      return null;
  }
}

export function Settings({
  name,
  onName,
  version,
  update,
  autoUpdate,
  onAutoUpdate,
  inRoom,
  install,
  fail,
}: {
  name: string;
  onName: (name: string) => void;
  version: string;
  update: Update;
  autoUpdate: boolean;
  onAutoUpdate: (enabled: boolean) => void;
  inRoom: boolean;
  install: () => void;
  fail: (error: unknown) => void;
}) {
  const [draft, setDraft] = useState(name);
  const changed = draft.trim() !== "" && draft.trim() !== name;
  const status = describeUpdate(update);
  const busy = update.type === "checking" || update.type === "downloading";
  return (
    <Page title="Ajustes">
      <form
        onSubmit={(event) => {
          event.preventDefault();
          api
            .setName(draft)
            .then((saved) => {
              onName(saved);
              setDraft(saved);
            })
            .catch(fail);
        }}
      >
        <label htmlFor="name" className="font-semibold">
          Seu nome
        </label>
        <p className="mb-2 text-muted">É como os outros veem você.</p>
        <div className="flex gap-2">
          <input
            id="name"
            value={draft}
            maxLength={40}
            onChange={(event) => setDraft(event.target.value)}
            className="h-9 w-72 rounded-md border border-line bg-sunken px-3 select-text"
          />
          <Button type="submit" tone="primary" disabled={!changed}>
            Salvar nome
          </Button>
        </div>
      </form>
      <section className="mt-9">
        <h2 className="font-semibold">Atualizações</h2>
        <p className="mt-1 mb-3 text-muted">Versão {version}</p>
        {update.type !== "unavailable" && (
          <>
            <Check
              checked={autoUpdate}
              onChange={(enabled) => {
                api.setAutoUpdate(enabled).then(() => onAutoUpdate(enabled), fail);
              }}
            >
              Atualizar sozinho quando eu fechar o Veyra
            </Check>
            <div className="mt-4 flex gap-2">
              {update.type === "ready" && (
                <Button tone="primary" disabled={inRoom} onClick={install}>
                  Atualizar agora
                </Button>
              )}
              <Button disabled={busy} onClick={() => void api.checkUpdate().catch(fail)}>
                Procurar atualização
              </Button>
            </div>
          </>
        )}
        {status && (
          <p role="status" className="mt-3 text-muted tabular-nums">
            {status}
            {update.type === "ready" && inRoom && " Saia da sala para atualizar."}
          </p>
        )}
      </section>
      <section className="mt-9">
        <h2 className="font-semibold">Privacidade</h2>
        <p className="mt-1 max-w-[62ch] text-muted">
          O vídeo vai direto do seu computador para o de quem assiste, cifrado, sem passar por servidores. Para vocês se
          acharem pela internet, o Veyra usa a rede pública do BitTorrent. Os computadores consultados nela veem o seu
          endereço IP, mas não o convite, os nomes nem o vídeo. Quem entra na sala também pode ver o seu IP.
          Para se atualizar, o Veyra consulta o GitHub, que também vê o seu IP.
        </p>
      </section>
    </Page>
  );
}
