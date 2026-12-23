import { useState } from "react";
import type { ReactNode } from "react";
import type { Rules } from "../api";
import { Button, Check, PasswordInput } from "./ui";

export const PASSWORD_MIN = 6;
export const PASSWORD_MAX = 64;

/** Senha, limite e visibilidade da sala. Serve para criar e para mudar. */
export function RulesForm({
  initial,
  action,
  submit,
  cancel,
}: {
  initial: Rules;
  action: string;
  submit: (rules: Rules) => Promise<void>;
  cancel: () => void;
}) {
  const [password, setPassword] = useState(initial.password ?? "");
  const [approval, setApproval] = useState(initial.approval);
  const [limit, setLimit] = useState(initial.capacity?.toString() ?? "");
  const [visible, setVisible] = useState(initial.visible);
  const [busy, setBusy] = useState(false);

  const secret = password.trim();
  const tooShort = secret !== "" && [...secret].length < PASSWORD_MIN;
  const badLimit = limit !== "" && !/^[1-9]\d{0,3}$/.test(limit);

  return (
    <form
      className="flex flex-col gap-7"
      onSubmit={(event) => {
        event.preventDefault();
        setBusy(true);
        void submit({
          password: secret || null,
          // Sem senha, o anfitrião sempre decide quem entra.
          approval: approval || !secret,
          capacity: limit ? Number(limit) : null,
          visible,
        }).finally(() => setBusy(false));
      }}
    >
      <Field id="password" label="Senha" hint="Quem recebe o convite também precisa dela. Deixe vazio para não usar.">
        <PasswordInput id="password" value={password} onChange={setPassword} />
        {tooShort && <p className="mt-2 text-warning">Use pelo menos {PASSWORD_MIN} caracteres.</p>}
        <div className={`mt-3 ${secret ? "" : "opacity-50"}`}>
          <Check checked={approval || !secret} disabled={!secret} onChange={setApproval}>
            Perguntar antes de deixar alguém novo entrar
          </Check>
        </div>
      </Field>
      <Field
        id="limit"
        label="Limite de pessoas"
        hint="Cada pessoa usa mais do envio da sua internet. Deixe vazio para não limitar."
      >
        <input
          id="limit"
          inputMode="numeric"
          placeholder="Sem limite"
          value={limit}
          onChange={(event) => setLimit(event.target.value.trim())}
          className="h-9 w-32 rounded-md border border-line bg-sunken px-3 tabular-nums select-text placeholder:text-muted"
        />
        {badLimit && <p className="mt-2 text-warning">Use um número de 1 a 9999.</p>}
      </Field>
      <Check checked={visible} onChange={setVisible}>
        Mostrar para quem está na minha rede
      </Check>
      <div className="flex gap-2">
        <Button type="submit" tone="primary" disabled={busy || tooShort || badLimit}>
          {action}
        </Button>
        <Button onClick={cancel}>Cancelar</Button>
      </div>
    </form>
  );
}

function Field({ id, label, hint, children }: { id: string; label: string; hint: string; children: ReactNode }) {
  return (
    <div>
      <label htmlFor={id} className="font-semibold">
        {label}
      </label>
      <p className="mb-2 text-muted">{hint}</p>
      {children}
    </div>
  );
}
