import { index, layout, route, type RouteConfig } from "@react-router/dev/routes";

export default [
  index("routes/home.tsx"),
  layout("routes/docs/layout.tsx", [
    route("docs", "routes/docs/introduction.tsx"),
    route("docs/installation", "routes/docs/installation.tsx"),
    route("docs/first-machine", "routes/docs/first-machine.tsx"),
    route("docs/how-it-works", "routes/docs/how-it-works.tsx"),
    route("docs/web-server", "routes/docs/web-server.tsx"),
    route("docs/reference/machine-exec", "routes/docs/machine-exec.tsx"),
  ]),
] satisfies RouteConfig;
