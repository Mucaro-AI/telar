import * as React from "react"

import { Button } from "@/components/ui/action-button"
import { t } from "@/lib/i18n"

/** Keeps an error while drawing in its place: without this, React takes the whole window down.
 *  "Show it again" draws anew with the state as it is, so running sessions aren't lost, as they
 *  would be by reloading. `inline`: one line in the thread instead of a page. */
export class Guard extends React.Component<{ inline?: boolean; children: React.ReactNode }, { error: unknown }> {
  state = { error: null as unknown }
  static getDerivedStateFromError(error: unknown) {
    return { error: error ?? "unknown error" }
  }
  render() {
    const { error } = this.state
    if (error === null) return this.props.children
    const again = <Button variant="secondary" size="sm" onClick={() => this.setState({ error: null })}>{t("Show it again")}</Button>
    if (this.props.inline)
      return (
        <div role="alert" className="flex items-center gap-3 rounded-xl bg-surface/60 px-3.5 py-2.5 text-sm text-muted-foreground">
          <p className="min-w-0 flex-1 [overflow-wrap:anywhere]">{t("This part can't be shown: {error}", { error: String(error) })}</p>
          {again}
        </div>
      )
    return (
      <div role="alert" className="flex min-h-svh flex-col items-center justify-center gap-4 bg-background p-6 text-center text-foreground">
        <h1 className="text-lg font-medium">{t("The window couldn't be drawn")}</h1>
        <p className="max-w-md text-sm text-muted-foreground">{t("Your sessions are safe, and running ones go on.")}</p>
        <pre className="max-h-40 max-w-full overflow-auto rounded-xl bg-surface px-3 py-2 text-start text-xs whitespace-pre-wrap text-muted-foreground">{String(error)}</pre>
        {again}
      </div>
    )
  }
}
