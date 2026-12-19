import { existsSync } from "node:fs";
import { extname, join, resolve } from "node:path";
import { reactRouter } from "@react-router/dev/vite";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig, loadEnv } from "vite";

const headers = {
  "Cross-Origin-Opener-Policy": "same-origin",
  "Cross-Origin-Embedder-Policy": "require-corp",
};

export default defineConfig(({ mode }) => {
  const { VITE_PLAYGROUND_URL } = loadEnv(mode, process.cwd());
  const proxy = VITE_PLAYGROUND_URL?.startsWith("/_playground/")
    ? {
        "/_playground/": {
          target: "http://127.0.0.1:4180",
          rewrite: (path: string) => path.slice("/_playground".length),
        },
      }
    : undefined;
  return {
    plugins: [
      {
        name: "playground-isolation",
        configureServer(server) {
          // React Router serves documents before Vite's static header middleware.
          server.middlewares.use((_request, response, next) => {
            for (const [name, value] of Object.entries(headers)) response.setHeader(name, value);
            next();
          });
        },
      },
      {
        name: "prerendered-pages",
        configurePreviewServer(server) {
          // Prerendered pages live in `<path>/index.html`; Vite only finds them with a trailing slash.
          const outDir = resolve(server.config.root, server.config.build.outDir);
          server.middlewares.use((request, _response, next) => {
            const [path, query] = request.url!.split("?");
            if (
              !path.endsWith("/") &&
              !extname(path) &&
              existsSync(join(outDir, path, "index.html"))
            )
              request.url = `${path}/index.html${query === undefined ? "" : `?${query}`}`;
            next();
          });
        },
      },
      tailwindcss(),
      reactRouter(),
    ],
    server: { strictPort: true, proxy },
    preview: { headers, strictPort: true, proxy },
  };
});
