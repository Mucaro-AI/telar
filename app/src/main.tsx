import { StrictMode, lazy, Suspense } from "react"
import { createRoot } from "react-dom/client"

import "./index.css"
import App from "./App.tsx"
import { Guard } from "@/components/guard"
import { applyTheme } from "@/lib/themes"

// Before first paint, so a saved light theme never flashes dark.
applyTheme(localStorage.getItem("telar.theme") ?? "night")

// Uncaught errors go to the app's stderr; the webview console isn't reachable in a build.
if ("__TAURI_INTERNALS__" in window) {
  const log = (m: unknown) => void import("@tauri-apps/api/core").then(({ invoke }) => invoke("ui_log", { message: String(m) }))
  window.addEventListener("error", (e) => log(`${e.message} at ${e.filename}:${e.lineno}`))
  window.addEventListener("unhandledrejection", (e) => log(e.reason instanceof Error ? `${e.reason.message} ${e.reason.stack}` : e.reason))
}

/** `/?fake` in a plain browser: a made-up core, so the UI can be worked on without the app. */
async function fake() {
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window) && new URLSearchParams(location.search).has("fake")) (await import("./dev/fake.ts")).install()
}

const root = createRoot(document.getElementById("root")!)
const Bench = lazy(() => import("./bench/Bench.tsx"))

async function benchLabel(): Promise<string | null> {
  if (!("__TAURI_INTERNALS__" in window)) return null
  const { invoke } = await import("@tauri-apps/api/core")
  return invoke<string | null>("bench_mode")
}

fake().then(benchLabel).then((label) =>
  root.render(
    label ? (
      <Suspense>
        <Bench label={label} />
      </Suspense>
    ) : (
      <StrictMode>
        <Guard>
          <App />
        </Guard>
      </StrictMode>
    )
  )
)
