import { Stack } from "./stack";

const environments = [
  {
    name: "Docker",
    time: "139 ms",
    disk: "16.0 MiB",
    scope: "Container layer",
    kernel: "Shared with host",
    reset: "Recreate container",
  },
  {
    name: "Nestlet",
    time: "805 ms",
    disk: "17.0 MiB",
    scope: "VM overlays",
    kernel: "Own kernel",
    reset: "Run again",
  },
  {
    name: "Debian 13 VM",
    time: "7.75 s",
    disk: "967 MiB",
    scope: "Installed system",
    kernel: "Own kernel",
    reset: "Restore snapshot",
  },
];

export function Why() {
  return (
    <section id="why" aria-labelledby="why-title">
      <div className="overflow-hidden bg-[#202522] bg-[radial-gradient(ellipse_at_62%_80%,#424843,transparent_64%)] text-fog">
        <div className="page-width relative pt-14 md:flex md:min-h-[min(48vw,768px)] md:items-center md:py-16">
          <div className="md:w-[42%]">
            <h2 id="why-title" className="mb-8 font-mono text-sm tracking-normal lg:mb-12">
              01 &nbsp; / &nbsp; Why Nestlet?
            </h2>
            <p className="-indent-[0.32em] font-display text-[clamp(4rem,7.3vw,7.3rem)] leading-[0.96] tracking-[-0.045em]">
              “Works on
              <br />
              my machine.”
            </p>
            <p className="mt-8 max-w-[31ch] text-lg lg:text-[1.375rem]">
              But did your script install everything it needs, or was it already there?
            </p>
            <p className="mt-5 max-w-[43ch] text-fog/85 lg:text-lg">
              Nestlet gives each run a fresh Linux machine. It’s a microVM: a virtual machine with
              its own kernel and just the devices it needs. When the command ends, the workspace
              goes with it.
            </p>
          </div>
          <Stack />
        </div>
      </div>
      <div className="page-width py-14 lg:py-24">
        <h3 className="section-title mb-10 text-balance lg:mb-16">
          Its own kernel. Under a second.
        </h3>
        <table
          aria-label="Local environments compared"
          className="w-full table-fixed text-left text-xs sm:text-base [&_th]:font-normal [&_tr]:border-t [&_tr]:border-basalt/20 max-sm:block max-sm:[&>*]:block max-sm:[&_tr]:grid max-sm:[&_tr]:grid-cols-3 max-sm:[&_th:first-child]:col-span-3 max-sm:[&_th:first-child]:pb-2 [&_td]:pr-1"
        >
          <thead>
            <tr className="text-base sm:text-xl lg:text-2xl [&_th]:py-4">
              <th scope="col" className="w-1/5 text-sm text-basalt/70 max-sm:sr-only">
                Environment
              </th>
              {environments.map(({ name }) => (
                <th scope="col" key={name}>
                  {name === "Nestlet" ? (
                    <span className="text-[1.14em] font-semibold tracking-[-0.065em]">nestlet</span>
                  ) : (
                    name
                  )}
                </th>
              ))}
            </tr>
          </thead>
          <tbody className="[&_th]:text-basalt/70 [&_tr]:max-sm:py-4 sm:[&_td]:py-5">
            <tr>
              <th scope="row">Mean startup</th>
              {environments.map(({ name, time }) => (
                <td key={name} className="align-top">
                  <span className="block font-display text-[clamp(1.8rem,5vw,5rem)] leading-tight tracking-[-0.04em]">
                    {time}
                  </span>
                  <span className="text-basalt/70 sm:text-sm">
                    {name === "Debian 13 VM" ? "Boot to login" : "CLI to output"}
                  </span>
                </td>
              ))}
            </tr>
            <tr>
              <th scope="row">Disk usage</th>
              {environments.map(({ name, disk, scope }) => (
                <td key={name} className="align-top">
                  <span className="block font-display text-[clamp(1.8rem,5vw,5rem)] leading-tight tracking-[-0.04em]">
                    {disk}
                  </span>
                  <span className="text-basalt/70 sm:text-sm">{scope}</span>
                </td>
              ))}
            </tr>
            <tr>
              <th scope="row">Linux kernel</th>
              {environments.map(({ name, kernel }) => (
                <td key={name}>{kernel}</td>
              ))}
            </tr>
            <tr className="border-b">
              <th scope="row">Start clean</th>
              {environments.map(({ name, reset }) => (
                <td key={name}>{reset}</td>
              ))}
            </tr>
          </tbody>
        </table>
      </div>
    </section>
  );
}
