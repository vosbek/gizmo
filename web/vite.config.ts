import process from "node:process"
import { defineConfig } from "vite"
import { viteSingleFile } from "vite-plugin-singlefile"

// The whole UI builds into one self-contained HTML file that the Rust binary
// embeds with include_str!, so cairn.exe ships with no loose assets.
export default defineConfig({
  plugins: [viteSingleFile()],
  resolve: { preserveSymlinks: true },
  server: {
    // `pnpm dev` talks to a running cairn.exe for data.
    proxy: { "/api": { target: "http://127.0.0.1:7878", changeOrigin: true } }
  },
  build: {
    outDir: process.env.CAIRN_UI_OUT ?? "../ui/dist",
    emptyOutDir: true,
    target: "es2022",
    chunkSizeWarningLimit: 4000
  }
})
