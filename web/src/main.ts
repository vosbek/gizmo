import { BrowserHost } from "@effect/ui/html"
import { Effect, Layer } from "effect"
import { App } from "./App.ts"
// Nationwide documentation type: Source Serif 4 for display, IBM Plex for text and code.
// Latin subsets only; vite-plugin-singlefile inlines them so the exe works offline.
import "@fontsource/ibm-plex-sans/latin-400.css"
import "@fontsource/ibm-plex-sans/latin-500.css"
import "@fontsource/ibm-plex-sans/latin-600.css"
import "@fontsource/ibm-plex-mono/latin-400.css"
import "@fontsource/ibm-plex-mono/latin-500.css"
import "@fontsource/source-serif-4/latin-600.css"
import "./styles.css"

Layer.launch(BrowserHost.mount(App, {}, document.getElementById("app")!)).pipe(Effect.runFork)
