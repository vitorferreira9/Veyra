import { Eye, EyeOff } from "lucide-react";
import { useState } from "react";
import type { ButtonHTMLAttributes, ReactNode } from "react";

type Tone = "primary" | "plain" | "danger";

const tones: Record<Tone, string> = {
  primary: "bg-leaf text-ink hover:bg-lime",
  plain: "bg-raised text-text hover:bg-line",
  danger: "bg-raised text-danger hover:bg-line",
};

export function Button({
  tone = "plain",
  className = "",
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { tone?: Tone }) {
  return (
    <button
      type="button"
      className={`inline-flex h-9 shrink-0 items-center justify-center gap-2 rounded-md px-3.5 font-semibold whitespace-nowrap transition-colors disabled:opacity-50 [&_svg]:size-4 ${tones[tone]} ${className}`}
      {...props}
    />
  );
}

export function IconButton({
  label,
  className = "",
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className={`inline-flex size-8 shrink-0 items-center justify-center rounded-md text-muted transition-colors hover:bg-line hover:text-text [&_svg]:size-4 ${className}`}
      {...props}
    />
  );
}

export function Select<T extends string | number>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: T;
  options: readonly (readonly [T, string])[];
  onChange: (value: T) => void;
}) {
  return (
    <select
      aria-label={label}
      title={label}
      className="h-9 rounded-md border border-line bg-graphite px-2.5 text-text"
      value={value}
      onChange={(event) => {
        const chosen = options.find(([option]) => String(option) === event.target.value);
        if (chosen) onChange(chosen[0]);
      }}
    >
      {options.map(([option, text]) => (
        <option key={option} value={option}>
          {text}
        </option>
      ))}
    </select>
  );
}

/** Começa escondida: o anfitrião pode estar mostrando esta tela. */
export function PasswordInput({
  id,
  value,
  onChange,
  autoFocus,
}: {
  id: string;
  value: string;
  onChange: (value: string) => void;
  autoFocus?: boolean;
}) {
  const [shown, setShown] = useState(false);
  return (
    <div className="flex h-9 w-72 items-center rounded-md border border-line bg-sunken pr-0.5 focus-within:outline-2 focus-within:outline-lime">
      <input
        id={id}
        type={shown ? "text" : "password"}
        value={value}
        maxLength={64}
        autoComplete="off"
        spellCheck={false}
        autoFocus={autoFocus}
        onChange={(event) => onChange(event.target.value)}
        className="h-full min-w-0 flex-1 bg-transparent px-3 outline-none select-text"
      />
      <IconButton label={shown ? "Esconder senha" : "Mostrar senha"} onClick={() => setShown(!shown)}>
        {shown ? <EyeOff /> : <Eye />}
      </IconButton>
    </div>
  );
}

export function Check({
  checked,
  disabled,
  onChange,
  children,
}: {
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
  children: ReactNode;
}) {
  return (
    <label className="flex w-fit cursor-pointer items-center gap-2 has-disabled:cursor-default">
      <input
        type="checkbox"
        className="size-4 accent-leaf"
        checked={checked}
        disabled={disabled}
        onChange={(event) => onChange(event.target.checked)}
      />
      <span>{children}</span>
    </label>
  );
}

export function Page({ title, children }: { title: string; children: ReactNode }) {
  return (
    <main className="min-w-0 flex-1 overflow-y-auto px-10 py-8">
      <h1 className="wide mb-6 text-2xl">{title}</h1>
      <div className="max-w-2xl">{children}</div>
    </main>
  );
}
