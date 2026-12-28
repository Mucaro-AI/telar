// The project's MCP servers, how each is doing in the open session, and the sign-in of the
// remote ones that ask for it.
import * as React from "react"
import { Button } from "@/components/ui/action-button"
import { Group, Row } from "@/components/page"
import { shell } from "@/lib/shell"
import type { Harness, McpStatus } from "@/lib/session"
import { t } from "@/lib/i18n"

/** What the core reports for a server that wants a sign-in (`mcp_auth::NEEDED`). */
export const NEEDED = "needs sign-in"

export function McpServers({ servers, live, cwd, onChanged }: { servers: Harness["mcp"]; live: McpStatus[] | null; cwd: string; onChanged: () => void }) {
  const [waiting, setWaiting] = React.useState<string | null>(null)
  const [problem, setProblem] = React.useState<{ server: string; why: string } | null>(null)
  const signIn = (server: string) => {
    setWaiting(server)
    setProblem(null)
    // A newer sign-in ends this one, and is the one waited for then.
    shell.mcpLogin(cwd, server).then(onChanged, (e) => setProblem({ server, why: String(e) })).finally(() => setWaiting((w) => (w === server ? null : w)))
  }
  const signOut = (server: string) => {
    setProblem(null)
    shell.mcpLogout(cwd, server).then(onChanged, (e) => setProblem({ server, why: String(e) }))
  }
  return (
    <Group>
      {servers.map((m) => {
        const st = live?.find((x) => x.server === m.name)
        const needed = st?.error === NEEDED
        const line = waiting === m.name ? t("Finish signing in in your browser")
          : needed ? (m.signed_in ? t("Signed in. Connects with your next message") : t("Needs sign-in"))
          : !st ? t("Starts with the next session")
          : st.ok ? t(st.tools === 1 ? "Connected · {n} tool" : "Connected · {n} tools", { n: st.tools })
          : t("Failed: {error}", { error: st.error ?? "" })
        const tone = needed && !m.signed_in ? "text-warning" : st && !st.ok && !needed ? "text-negative" : ""
        return (
          <Row
            key={m.name}
            mono
            title={m.name}
            hint={<span role="status" className={tone}>{line}</span>}
            below={problem?.server === m.name && <p role="alert" className="text-xs break-words text-negative">{problem.why}</p>}
          >
            {waiting === m.name ? <Button variant="quiet" onClick={() => void shell.mcpCancel()}>{t("Cancel")}</Button>
              : needed && !m.signed_in ? <Button variant="secondary" aria-label={t("Sign in to {server}", { server: m.name })} onClick={() => signIn(m.name)}>{t("Sign in")}</Button>
              : m.signed_in && <Button variant="quiet" aria-label={t("Sign out of {server}", { server: m.name })} onClick={() => signOut(m.name)}>{t("Sign out")}</Button>}
          </Row>
        )
      })}
    </Group>
  )
}
