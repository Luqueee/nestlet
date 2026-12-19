import type { Config } from "@react-router/dev/config";

// `true` prerenders every route without URL parameters: the home page and the docs.
export default { ssr: false, prerender: true } satisfies Config;
