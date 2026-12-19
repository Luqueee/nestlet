import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { links } from "../../links";
import { mountHardware } from "./hardware";
import "./playground.css";

const terminalUrl = import.meta.env.VITE_PLAYGROUND_URL;

function PowerIcon() {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
    >
      <path d="M12 2v10M6 5a9 9 0 1 0 12 0" />
    </svg>
  );
}

function Terminal({ onExit }: { onExit: () => void }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [status, setStatus] = useState(terminalUrl ? "loading" : "unavailable");
  useEffect(() => {
    if (!terminalUrl) return;
    const origin = new URL(terminalUrl, window.location.href).origin;
    const unavailable = () => setStatus("unavailable");
    let timeout = window.setTimeout(unavailable, 5000);
    function receive(event: MessageEvent) {
      if (event.origin !== origin || event.source !== frame.current?.contentWindow) return;
      if (event.data === "playground:starting") {
        clearTimeout(timeout);
        timeout = window.setTimeout(unavailable, 60000);
        return;
      }
      if (event.data === "playground:exit") onExit();
      else if (event.data === "playground:ready") setStatus("ready");
      else if (event.data === "playground:error") setStatus("unavailable");
      else return;
      clearTimeout(timeout);
    }
    window.addEventListener("message", receive);
    return () => {
      clearTimeout(timeout);
      window.removeEventListener("message", receive);
    };
  }, [onExit]);
  return (
    <div className="terminal-case" data-status={status}>
      <div className="terminal-bar">
        <span className="flex items-center gap-3 font-mono text-sm tracking-normal">
          <span className="terminal-led" aria-hidden="true" />
          bash
        </span>
        <button type="button" onClick={onExit}>
          <PowerIcon />
          Power off
        </button>
      </div>
      <div className="terminal-screen">
        <div className="relative h-56 md:h-72">
          {status !== "unavailable" && (
            <iframe
              ref={frame}
              title="Interactive Bash terminal"
              className="block size-full border-0"
              referrerPolicy="origin"
              allow="cross-origin-isolated"
              src={terminalUrl}
            />
          )}
          {status !== "ready" && (
            <div
              role="status"
              className="absolute inset-0 bg-[#151b18] font-mono text-sm tracking-normal text-stone-light"
            >
              {status === "loading" ? (
                "Starting Linux…"
              ) : (
                <>
                  The terminal couldn’t start here.{" "}
                  {terminalUrl && (
                    <a
                      className="underline underline-offset-4"
                      href={terminalUrl}
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      Open in a new tab
                    </a>
                  )}
                  {terminalUrl && " or "}
                  <Link
                    className="underline underline-offset-4"
                    to={links.quickstart}
                    viewTransition
                  >
                    Try Nestlet locally
                  </Link>
                </>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

export function Playground() {
  const [on, setOn] = useState(false);
  const surface = useRef<HTMLCanvasElement>(null);
  const key = useRef<HTMLButtonElement>(null);
  const hardware = useRef<ReturnType<typeof mountHardware>>(undefined);
  const action = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const canvas = surface.current!;
    const section = canvas.closest("section")!;
    if (location.hash === "#playground") section.scrollIntoView({ behavior: "instant" });
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting) return;
      observer.disconnect();
      hardware.current = mountHardware(canvas, key.current!, section.dataset.power === "on");
      if (hardware.current) section.dataset.rendered = "true";
    });
    observer.observe(section);
    function dispose() {
      observer.disconnect();
      hardware.current?.dispose();
      hardware.current = undefined;
      delete section.dataset.rendered;
    }
    canvas.addEventListener("webglcontextlost", dispose);
    return () => {
      canvas.removeEventListener("webglcontextlost", dispose);
      dispose();
    };
  }, []);
  useEffect(() => {
    hardware.current?.power(on);
  }, [on]);
  function off() {
    setOn(false);
    action.current?.focus({ preventScroll: true });
  }
  return (
    <section
      id="playground"
      data-power={on ? "on" : "off"}
      className="playground relative overflow-hidden bg-[#202522] text-fog"
    >
      <div className="relative mx-auto max-w-[1600px] playground-stage">
        <canvas
          ref={surface}
          aria-hidden="true"
          className="pointer-events-none absolute inset-0 size-full"
        />
        <div className="static-pc" aria-hidden="true" />
        <p className="playground-index font-mono text-sm tracking-normal">
          04 &nbsp; / &nbsp; Browser playground
        </p>
        <div className="playground-intro" inert={on}>
          <h2 className="font-display leading-[.93] tracking-[-.04em]">
            Out of the box.
            <br />
            Into the shell.
          </h2>
          <div className="playground-start">
            <p>
              Start a Linux shell in this tab.
              <br />
              No install, no account.
            </p>
            <div className="mt-6 flex items-center gap-5">
              <button ref={action} type="button" className="power-on" onClick={() => setOn(true)}>
                <span>
                  <PowerIcon />
                </span>
                Power on
              </button>
              {terminalUrl && <span className="font-mono text-sm text-[#c6cbc8]">~31 MB</span>}
            </div>
          </div>
        </div>
        <div className="playground-shell" inert={!on}>
          <h2 className="font-display text-[clamp(3rem,5.6vw,5.25rem)] leading-none tracking-[-.035em]">
            Your turn.
          </h2>
          {on && <Terminal onExit={off} />}
        </div>
        <button
          ref={key}
          type="button"
          className="machine-key"
          aria-label={on ? "Power off the mini PC" : "Power on the mini PC"}
          aria-pressed={on}
          onClick={() => setOn(!on)}
        >
          <span aria-hidden="true" />
        </button>
      </div>
    </section>
  );
}
