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
      tailwindcss(),
      reactRouter(),
    ],
    server: { strictPort: true, proxy },
    preview: { headers, strictPort: true, proxy },
  };
});
