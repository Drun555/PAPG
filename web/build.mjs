import { build } from "esbuild";
import { resolve } from "node:path";
import { execFileSync } from "node:child_process";
await build({
  entryPoints: ["app.jsx"],
  outfile: "app.min.js",
  bundle: true,
  minify: true,
  jsx: "automatic",
  alias: { "@": resolve("vendor/pixelact") },
  loader: { ".css": "empty" },
  define: { "process.env.NODE_ENV": '"production"' },
});
execFileSync(
  "node_modules/.bin/tailwindcss",
  ["-i", "theme.css", "-o", "app.min.css", "--minify"],
  { stdio: "inherit" },
);
