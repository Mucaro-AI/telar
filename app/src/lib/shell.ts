// What the window around the conversation asks of the core: the session list's own data
// (titles, pins, archive), projects, settings.toml and trust. See src-tauri/src/sessions.rs
// and settings.rs.
import { invoke } from "@tauri-apps/api/core"
import type { KeySource, SessionRow } from "@/lib/session"

export type Rules = { allow: string[]; ask: string[]; deny: string[] }
export type SettingsFile = {
  model: string | null
  small_model: string | null
  fallback: string[] | null
  effort: string | null
  max_cost: number | null
  permissions: Rules
  sandbox: { enabled: boolean | null; network: boolean | null; writable: string[] | null; readable: string[] | null }
  modes: string[] | null
  projects: Record<string, { permissions: Rules }>
}
type Broken = { error: string }
export type SettingsPage = {
  file: string
  folder: string
  user: SettingsFile | Broken
  /** The trusted project's own file, which overrides the user's; null without one. */
  project: SettingsFile | Broken | null
  managed: SettingsFile | Broken | null
  managed_file: string
  /** Why the sandbox can't run on this computer. */
  sandbox_error: string | null
}
export const readable = (f: SettingsFile | Broken | null | undefined): SettingsFile | null => (f && !("error" in f) ? f : null)

export type Scalar = "model" | "small_model" | "effort" | "max_cost" | "sandbox.enabled" | "sandbox.network"
export type List = "fallback" | "plugins.enabled" | "sandbox.writable" | "sandbox.readable" | "permissions.allow" | "permissions.ask" | "permissions.deny"

export type Review = {
  folder: string
  trusted_by: string[]
  /** It was trusted, but its files turn on something else now. */
  changed: boolean
  items: { kind: "hook" | "mcp" | "settings" | "command" | "recipe"; name: string; text: string; mark: string }[]
  /** After a change: the marks of the items not reviewed yet, and the names of those gone. */
  new: string[]
  gone: string[]
  lsp: string[]
}

/** The servers in providers.toml. `key` says where the key named `key_env` was found. */
export type OwnProviders = {
  file: string
  /** Why the whole file can't be read. */
  error: string | null
  list: ({ name: string; error: string } | { name: string; error?: undefined; base: string; key_env: string | null; key: KeySource })[]
}

/** Another coding agent, from the public registry or acp.toml. */
export type OtherAgent = {
  name: string
  label: string
  about: string
  version: string
  site: string
  license: string
  connected: boolean
  /** Its program is on this computer already. */
  here: boolean
  update: boolean
  /** What connecting it runs or downloads. */
  how: string
  /** Why it can't be connected with a click. */
  no: string | null
  first: boolean
}
/** A sign-in the agent offers: in a terminal with that command, else by itself. */
export type AgentMethod = { id: string; name: string; about: string; terminal: string[] | null }
/** Null: cancelled. */
export type AgentState = { state: "ready" } | { state: "sign_in"; methods: AgentMethod[] } | null

export const shell = {
  /** Asks the registry on the network. */
  agents: () => invoke<OtherAgent[]>("agents_list"),
  agentsConnected: () => invoke<OtherAgent[]>("agents_connected"),
  agentConnect: (name: string) => invoke<AgentState>("agent_connect", { name }),
  agentSignIn: (name: string, method: string) => invoke<AgentState>("agent_sign_in", { name, method }),
  agentCancel: () => invoke("agent_cancel"),
  agentRemove: (name: string) => invoke("agent_remove", { name }),
  /** Opens the browser and resolves once the sign-in is finished or cancelled there or by `mcpCancel`. */
  mcpLogin: (cwd: string, server: string) => invoke("mcp_login", { cwd, server }),
  mcpCancel: () => invoke("mcp_login_cancel"),
  mcpLogout: (cwd: string, server: string) => invoke("mcp_logout", { cwd, server }),
  /** An empty title goes back to the first message. */
  rename: (id: string, title: string) => invoke("set_session_meta", { id, title }),
  pin: (id: string, pinned: boolean) => invoke("set_session_meta", { id, pinned }),
  archive: (id: string, archived: boolean) => invoke("set_session_meta", { id, archived }),
  archived: () => invoke<SessionRow[]>("list_sessions", { limit: 1000, archived: true }),
  /** Moves the conversation to the trash folder; resolves to the folders moved, for `restore`. */
  remove: (id: string) => invoke<string[]>("delete_session", { id }),
  restore: (ids: string[]) => invoke("restore_sessions", { ids }),
  projects: () => invoke<string[]>("list_projects"),
  settings: (cwd: string) => invoke<SettingsPage>("settings_get", { cwd }),
  set: (key: Scalar, value: string | number | boolean | null) => invoke("settings_set", { key, value }),
  add: (key: List, add: string, project?: string) => invoke("settings_list", { key, add, project }),
  drop: (key: List, remove: string, project?: string) => invoke("settings_list", { key, remove, project }),
  providers: () => invoke<OwnProviders>("providers_get"),
  /** `keyed`: it takes a key, which is saved separately (`actions.saveKey`). */
  addProvider: (name: string, base: string, keyed: boolean) => invoke("provider_add", { name, base, keyed }),
  removeProvider: (name: string) => invoke("provider_remove", { name }),
  review: (cwd: string) => invoke<Review>("trust_review", { cwd }),
  /** Trusts the folder as reviewed; with null, withdraws the trust. */
  trust: (cwd: string, seen: Review | null) => invoke("trust_set", { cwd, seen }),
  quit: () => invoke("quit"),
}
