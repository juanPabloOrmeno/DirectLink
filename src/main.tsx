import React, { useState, useEffect, useRef } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  ArrowLeftRight,
  ArrowUpRight,
  ArrowDownLeft,
  Copy,
  File,
  LockKeyhole,
  Paperclip,
  Plus,
  Send,
  ShieldCheck,
  X,
  Monitor,
  Link2,
} from "lucide-react";
import "./style.css";

type Peer = { id: string; name: string; online: boolean };
type Job = {
  id: string;
  peer: string;
  mine: boolean;
  name: string;
  status: string;
  size: number;
  done: number;
  error: string;
};
type View = {
  id: string;
  direct?: boolean;
  relayNext?: boolean;
  contacts: Peer[];
  pending: string[];
  jobs: Job[];
  messages: {
    peer: string;
    mine: boolean;
    id: string;
    text: string;
    time: number;
  }[];
};
const call = <T = string,>(op: string, id = "", value = "") =>
  invoke<T>("action", { op, id, value });
const size = (n: number) =>
  n < 1024
    ? n + " B"
    : n < 1048576
      ? (n / 1024).toFixed(1) + " KiB"
      : (n / 1048576).toFixed(1) + " MiB";
function App() {
  const [v, set] = useState<View>({
    id: "",
    contacts: [],
    pending: [],
    jobs: [],
    messages: [],
  });
  const [selected, select] = useState(""),
    [tab, show] = useState(""),
    [code, codeSet] = useState(""),
    [ticket, ticketSet] = useState("");
  const [external, address] = useState("");
  const [alias, name] = useState(""),
    [text, type] = useState(""),
    [error, err] = useState(""),
    [busy, wait] = useState("");
  const end = useRef<HTMLDivElement>(null);
  const attempt = useRef(0);
  const refresh = () =>
    call<View>("view")
      .then(set)
      .catch((e) => err(String(e)));
  useEffect(() => {
    refresh();
    const unlisten = listen("incoming-request", () => {
      attempt.current++;
      wait("");
      err("");
      refresh();
    });
    const t = setInterval(refresh, 1000);
    return () => {
      clearInterval(t);
      void unlisten.then((stop) => stop());
    };
  }, []);
  const p = v.contacts.find((c) => c.id === selected);
  const pending = v.pending[0];
  const pasted = ticket.trim();
  const invitationError =
    !pasted || pasted.startsWith("directlink:")
      ? ""
      : /^[a-f0-9]{64}$/i.test(pasted)
        ? "Pegaste una identidad pública. En el otro equipo, abre Nueva conexión → Generar invitación → Copiar invitación."
        : "Pega la invitación completa, incluido el prefijo directlink:";
  const jobs = v.jobs.filter((j) => !p || j.peer === p.id);
  const messages = v.messages.filter((m) => m.peer === p?.id);
  useEffect(() => end.current?.scrollIntoView(), [messages.length, selected]);
  async function run(fn: () => Promise<unknown>, label = "") {
    err("");
    if (label) wait(label);
    try {
      await fn();
      await refresh();
    } catch (e) {
      err(String(e));
    } finally {
      if (label) wait("");
    }
  }
  function close() {
    attempt.current++;
    wait("");
    err("");
    show("");
    name("");
    ticketSet("");
  }
  function connect() {
    if (pending) {
      run(async () => {
        await call("approve", pending, alias.trim());
        codeSet("");
        select(pending);
        close();
      }, "Guardando…");
      return;
    }
    const current = ++attempt.current;
    async function request() {
      err("");
      wait("Contactando con el otro equipo…");
      try {
        while (current === attempt.current) {
          const id = await call<string | null>("join", alias.trim(), ticket);
          if (current !== attempt.current) return;
          if (id) {
            select(id);
            close();
            await refresh();
            return;
          }
          wait("Solicitud recibida. Esperando que el otro equipo acepte…");
          await new Promise((resolve) => setTimeout(resolve, 1500));
        }
      } catch (e) {
        if (current === attempt.current) {
          wait("");
          err(String(e));
        }
      }
    }
    void request();
  }
  function file() {
    run(async () => {
      const path = await open();
      if (path && p) await call("file", p.id, path);
    }, "Preparando archivo…");
  }
  function card(j: Job) {
    const percent =
      j.status === "listo" ? 100 : Math.floor((j.done * 100) / (j.size || 1));
    const control = (op: string) => run(() => call(op, j.id));
    return (
      <article key={j.id}>
        <div className="flex items-center gap-2">
          {j.mine ? <ArrowUpRight /> : <ArrowDownLeft />}
          <b className="truncate" title={j.name}>
            {j.name}
          </b>
        </div>
        <small>
          {!p && `${v.contacts.find((c) => c.id === j.peer)?.name} · `}
          {j.mine ? "Envío" : "Descarga"} · {size(j.size)} · {j.status}
        </small>
        <progress max="100" value={percent} />
        <small>
          {size(j.done)} · {percent}%
        </small>
        {j.error && <p className="text-red-700 break-all">{j.error}</p>}
        {!["listo", "cancelado"].includes(j.status) && (
          <div className="flex gap-2 mt-3">
            {j.status === "pendiente" ? (
              <button
                onClick={() =>
                  run(async () => {
                    const path = await save({ defaultPath: j.name });
                    if (path) await call("accept", j.id, path);
                  })
                }
              >
                Guardar
              </button>
            ) : j.status === "pausado" ? (
              <button onClick={() => control("resume")}>Reanudar</button>
            ) : (
              <button onClick={() => control("pause")}>Pausar</button>
            )}
            <button className="quiet" onClick={() => control("cancel")}>
              Cancelar
            </button>
          </div>
        )}
      </article>
    );
  }
  return (
    <div className="flex h-screen">
      <aside className="flex flex-col">
        <h1>
          <ArrowLeftRight />
          DirectLink
        </h1>
        <button className="primary" onClick={() => show("new")}>
          <Plus /> Nueva conexión
        </button>
        <label>CONTACTOS · {v.contacts.length}</label>
        <div className="flex-1 overflow-auto">
          {v.contacts
            .sort((a, b) => a.name.localeCompare(b.name))
            .map((c) => (
              <button
                key={c.id}
                className={"peer " + (p === c ? "active" : "")}
                onClick={() => {
                  select(c.id);
                  type("");
                }}
              >
                <span className={"dot " + (c.online ? "up" : "")} />
                <span className="truncate">{c.name}</span>
              </button>
            ))}
          {!v.contacts.length && <p>Aún no hay equipos vinculados.</p>}
        </div>
        <button
          className="peer"
          onClick={() => {
            select("");
            type("");
          }}
        >
          <File /> Transferencias
        </button>
        <label>MI IDENTIDAD · {v.direct ? "DIRECTO" : "RELAY AUTO"}</label>
        <button
          title={`Identidad pública para verificar el equipo: ${v.id}`}
          className="peer font-mono"
          onClick={() => run(() => navigator.clipboard.writeText(v.id))}
        >
          {v.id.slice(0, 14)}… <Copy />
        </button>
        <small className="px-3 text-slate-300">
          Solo para verificar. Para vincular, usa Nueva conexión.
        </small>
      </aside>
      <main className="flex flex-1 min-w-0 flex-col">
        <header>
          <div className="flex items-center gap-3">
            <Monitor />
            <b>{p?.name || "Mi espacio"}</b>
            {p && (
              <small title={p.id}>
                {p.online ? "En línea" : "Sin conexión"} · {p.id.slice(0, 10)}
              </small>
            )}
          </div>
          <small className="flex items-center gap-2">
            <LockKeyhole /> Cifrado de extremo a extremo
          </small>
        </header>
        <div className="flex min-h-0 flex-1">
          {p ? (
            <section className="flex flex-1 flex-col min-w-0">
              <div className="overflow-auto flex-1 p-6">
                {!messages.length && (
                  <p className="text-center mt-10">
                    Escribe tu primer mensaje a {p.name}.
                  </p>
                )}
                {messages.map((m) => (
                  <div
                    className={"bubble " + (m.mine ? "mine" : "")}
                    key={m.id}
                  >
                    {m.text}
                    <small>
                      {new Date(m.time * 1000).toLocaleTimeString("es", {
                        hour: "2-digit",
                        minute: "2-digit",
                      })}
                    </small>
                  </div>
                ))}
                <div ref={end} />
              </div>
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  if (!busy && text.trim())
                    run(async () => {
                      await call("chat", p.id, text);
                      type("");
                    }, "Enviando…");
                }}
              >
                <button
                  title="Adjuntar archivo"
                  type="button"
                  disabled={!!busy}
                  className="quiet"
                  onClick={file}
                >
                  <Paperclip />
                </button>
                <input
                  disabled={!!busy}
                  placeholder="Escribe un mensaje…"
                  value={text}
                  onChange={(e) => type(e.target.value)}
                />
                <button disabled={!!busy || !text.trim()} title="Enviar">
                  <Send />
                </button>
              </form>
            </section>
          ) : (
            !jobs.length && (
              <section className="welcome">
                <div className="symbol">
                  <Link2 size={40} />
                </div>
                <h2>Conecta dos equipos</h2>
                <p>
                  Comparte archivos y mensajes en privado. Las descargas
                  interrumpidas continúan al reconectar.
                </p>
                <button onClick={() => show("new")}>
                  <Plus /> Vincular equipo
                </button>
                <small>
                  <ShieldCheck /> Tus contactos se guardan en este dispositivo.
                </small>
              </section>
            )
          )}
          {(p || jobs.length > 0) && (
            <div
              className={
                "overflow-auto p-5 border-l border-slate-200 " +
                (p ? "w-[245px]" : "flex-1")
              }
            >
              <b>Transferencias · {jobs.length}</b>
              {!jobs.length && (
                <p className="mt-4">Adjunta un archivo para comenzar.</p>
              )}
              {jobs.map(card)}
            </div>
          )}
        </div>
      </main>
      {(tab || pending) && (
        <div className="overlay">
          <div className="panel">
            <div className="flex justify-between items-center">
              <h2>{pending ? "Solicitud de conexión" : "Nueva conexión"}</h2>
              {!pending && (
                <button className="quiet" onClick={close}>
                  <X />
                </button>
              )}
            </div>
            {pending ? (
              <>
                <p>
                  Compara esta identidad con la del otro dispositivo antes de
                  aceptar.
                </p>
                <code>{pending}</code>
              </>
            ) : (
              <>
                <p>
                  Genera un código de un solo uso. Compártelo por un canal
                  privado. Caduca en 24 horas o al salir de la app. Las
                  transferencias no tienen límite de tiempo.
                </p>
                <details className="mb-3">
                  <summary>
                    Modo Internet · {v.direct ? "desactivado" : "activo"}
                  </summary>
                  <p>
                    Si no se encuentran, activa este modo en ambos equipos. Iroh
                    intentará conectar directamente y podrá usar sus relays
                    públicos con cifrado de extremo a extremo.
                  </p>
                  <button
                    disabled={!!busy}
                    className="quiet"
                    onClick={() =>
                      run(async () => {
                        await call("relay", "", v.relayNext ? "off" : "on");
                        codeSet("");
                      })
                    }
                  >
                    {v.relayNext ? "Desactivar" : "Activar"} modo Internet
                  </button>
                </details>
                {v.relayNext === v.direct && (
                  <p role="status">
                    Cambio guardado. Sal completamente de DirectLink y vuelve a
                    abrirlo. Genera una invitación nueva.
                  </p>
                )}
                {v.direct && (
                  <details className="mb-3">
                    <summary>Otra red · dirección pública opcional</summary>
                    <p>
                      Redirige el puerto UDP 48576 a este equipo e indica tu IP
                      pública y puerto antes de generar la invitación.
                    </p>
                    <input
                      value={external}
                      onChange={(e) => address(e.target.value)}
                      placeholder="203.0.113.5:48576"
                    />
                  </details>
                )}
                {code && (
                  <textarea
                    readOnly
                    onClick={(e) => e.currentTarget.select()}
                    value={code}
                  />
                )}
                <div className="flex gap-2">
                  <button
                    disabled={!!busy}
                    onClick={() =>
                      run(
                        async () => codeSet(await call("invite", "", external)),
                        "Preparando invitación…",
                      )
                    }
                  >
                    {code ? "Regenerar" : "Generar invitación"}
                  </button>
                  {code && (
                    <button
                      className="quiet"
                      onClick={() =>
                        run(() => navigator.clipboard.writeText(code))
                      }
                    >
                      <Copy /> Copiar invitación
                    </button>
                  )}
                </div>
                <hr className="my-5 border-slate-200" />
                <b>¿Recibiste una invitación del otro equipo?</b>
                <textarea
                  disabled={!!busy}
                  placeholder="Pega aquí directlink:…"
                  aria-invalid={!!invitationError}
                  value={ticket}
                  onChange={(e) => ticketSet(e.target.value)}
                />
                {invitationError && (
                  <p role="alert" className="text-red-700">
                    {invitationError}
                  </p>
                )}
              </>
            )}
            <input
              disabled={!!busy && !pending}
              maxLength={48}
              placeholder="Nombre local del contacto"
              value={alias}
              onChange={(e) => name(e.target.value)}
            />
            <div className="flex gap-2 mt-4">
              <button
                disabled={
                  !alias.trim() ||
                  (!pending && (!pasted || !!invitationError)) ||
                  (!!busy && (!pending || busy === "Guardando…"))
                }
                onClick={connect}
              >
                {pending ? "Aceptar" : "Conectar"}
              </button>
              {pending && (
                <button
                  className="quiet"
                  onClick={() =>
                    run(async () => {
                      await call("reject");
                      codeSet("");
                      close();
                    })
                  }
                >
                  Rechazar
                </button>
              )}
            </div>
          </div>
        </div>
      )}
      {(error || busy) && (
        <div className="notice" onClick={() => err("")}>
          {error || busy}
        </div>
      )}
    </div>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
