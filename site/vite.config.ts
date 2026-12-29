import { createHash } from "node:crypto";
import { resolve } from "node:path";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin } from "vite";

/**
 * Lets the page run only its own files. GitHub Pages cannot send this as a
 * header. Not for `vite dev`, which adds inline scripts of its own.
 */
const contentPolicy: Plugin = {
  name: "content-policy",
  apply: "build",
  transformIndexHtml: {
    order: "post",
    handler(html) {
      const inline = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)].map(
        ([, code]) => `'sha256-${createHash("sha256").update(code).digest("base64")}'`,
      );
      const content = [
        "default-src 'self'",
        `script-src 'self' ${inline.join(" ")}`,
        // The interface parts add their own styles.
        "style-src 'self' 'unsafe-inline'",
        "object-src 'none'",
        "base-uri 'none'",
        "form-action 'none'",
      ].join("; ");
      return [
        {
          tag: "meta",
          attrs: { "http-equiv": "Content-Security-Policy", content },
          injectTo: "head-prepend",
        },
      ];
    },
  },
};

export default defineConfig({
  plugins: [tailwindcss(), react(), contentPolicy],
  resolve: {
    alias: {
      "@": resolve(import.meta.dirname, "src"),
    },
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes("node_modules/motion")) {
            return "motion";
          }
          if (id.includes("node_modules/@ui-sdk")) {
            return "ui-sdk";
          }
          if (id.includes("node_modules/react") || id.includes("node_modules/lucide-react")) {
            return "vendor";
          }
        },
      },
    },
  },
});
