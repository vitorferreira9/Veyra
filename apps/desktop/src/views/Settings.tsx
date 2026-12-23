import { useState } from "react";
import { api } from "../api";
import { Button, Page } from "../components/ui";

export function Settings({
  name,
  onName,
  fail,
}: {
  name: string;
  onName: (name: string) => void;
  fail: (error: unknown) => void;
}) {
  const [draft, setDraft] = useState(name);
  const changed = draft.trim() !== "" && draft.trim() !== name;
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
        <h2 className="font-semibold">Privacidade</h2>
        <p className="mt-1 max-w-[62ch] text-muted">
          O vídeo vai direto do seu computador para o de quem assiste, cifrado, sem passar por servidores. Para vocês se
          acharem pela internet, o Veyra usa a rede pública do BitTorrent. Os computadores consultados nela veem o seu
          endereço IP, mas não o convite, os nomes nem o vídeo. Quem entra na sala também pode ver o seu IP.
        </p>
      </section>
    </Page>
  );
}
