import { useState } from "react";
import { PASSWORD_MIN } from "../components/RulesForm";
import { Button, PasswordInput } from "../components/ui";

/** A sala existe, mas pede uma senha. */
export function Locked({
  wrong,
  enter,
  leave,
}: {
  wrong: boolean;
  enter: (password: string) => void;
  leave: () => void;
}) {
  const [password, setPassword] = useState("");
  return (
    <main className="flex min-w-0 flex-1 flex-col items-center justify-center bg-sunken p-8">
      <form
        className="w-80"
        onSubmit={(event) => {
          event.preventDefault();
          enter(password);
        }}
      >
        <label htmlFor="room-password" className="wide text-2xl">
          Esta sala tem senha
        </label>
        <p role={wrong ? "alert" : undefined} className={`mt-2 mb-4 ${wrong ? "text-warning" : "text-muted"}`}>
          {wrong ? "Senha incorreta. Confira com o anfitrião." : "Peça a senha para quem enviou o convite."}
        </p>
        <PasswordInput id="room-password" value={password} onChange={setPassword} autoFocus />
        <div className="mt-4 flex gap-2">
          <Button type="submit" tone="primary" disabled={[...password.trim()].length < PASSWORD_MIN}>
            Entrar na sala
          </Button>
          <Button onClick={leave}>Cancelar</Button>
        </div>
      </form>
    </main>
  );
}
