import path from "node:path";

import tailwindcss from "@tailwindcss/vite";
import { fumadocsMdx } from "fumadocs-mdx/vite";
import press from "fumapress/vite";
import { defineConfig } from "vite-plus";

import { wgslToGlsl } from "./plugins/wgsl-to-glsl";

export default defineConfig({
  optimizeDeps: {
    exclude: ["@base-ui/react"],
  },
  resolve: {
    tsconfigPaths: true,
    alias: {
      "lucide-react": path.resolve(import.meta.dirname, "src/lib/lucide-shim.ts"),
    },
  },
  plugins: [
    press({
      adapter: "waku/adapters/cloudflare",
      components: "./src/components/mdx.tsx",
    }),
    fumadocsMdx(),
    tailwindcss(),
    wgslToGlsl(),
  ],
});
