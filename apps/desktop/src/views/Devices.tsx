import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import type { Device, Trust } from "../api";
import { Page, Select } from "../components/ui";

const options = [
  ["ask", "Perguntar sempre"],
  ["trusted", "Aceitar sempre"],
  ["blocked", "Bloqueado"],
] as const;

const date = new Intl.DateTimeFormat("pt-BR", { dateStyle: "medium", timeStyle: "short" });

export function Devices({ fail }: { fail: (error: unknown) => void }) {
  const [devices, setDevices] = useState<Device[] | null>(null);
  const refresh = useCallback(() => {
    api.listDevices().then(setDevices).catch(fail);
  }, [fail]);
  useEffect(refresh, [refresh]);

  const change = (id: string, trust: Trust) => {
    api.setTrust(id, trust).then(refresh, fail);
  };

  return (
    <Page title="Dispositivos">
      {devices?.length === 0 && <p className="text-muted">Quem pedir para entrar nas suas salas aparece aqui.</p>}
      <ul className="divide-y divide-line">
        {devices?.map((device) => (
          <li key={device.id} className="flex items-center gap-4 py-3">
            <div className="min-w-0 flex-1">
              <p className="truncate font-semibold">{device.name}</p>
              <p className="truncate text-muted">
                Visto em {date.format(device.lastSeen * 1000)}, código {device.id.slice(0, 10)}
              </p>
            </div>
            <Select
              label={`Quando ${device.name} pedir para entrar`}
              value={device.trust}
              options={options}
              onChange={(trust) => change(device.id, trust)}
            />
          </li>
        ))}
      </ul>
    </Page>
  );
}
