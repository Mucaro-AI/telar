import * as React from "react";

import { Card, CardContent } from "@/components/ui/card";
import {
  Command,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";

const PINNED = ["New session", "Switch model", "Compact context"];

const PAGES = [
  "New session",
  "Switch model",
  "Compact context",
  "Permission mode: ask",
  "Profile: minimal",
  "Open AGENTS.md",
  "Improve this harness (Evolve)",
  "Settings",
];

export type CommandLabels = {
  placeholder: string;
  pages: string;
  agent: string;
  pinned: string;
  ask: (words: string) => string;
  asked: (words: string) => string;
};

const LABELS: CommandLabels = {
  placeholder: "Search or ask…",
  pages: "Pages",
  agent: "Agent",
  pinned: "Pinned",
  ask: (words) => `Ask about “${words}”`,
  asked: (words) => `Asked the agent: “${words}”`,
};

/** Without case and accents, so "codigo" finds "código". */
const fold = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
const MOVES = ["ArrowDown", "ArrowUp", "Home", "End"];

// At rest the list is the pinned places; once a letter is typed it is the
// search, and its last row always hands the words to the agent.
function AskFallbackCommand({
  onAsk,
  onPick,
  pages = PAGES,
  pinned = PINNED,
  onQueryChange,
  results,
  firstResult,
  resting,
  labels: labelOverrides,
}: {
  onAsk?: (words: string) => void;
  onPick?: (page: string) => void;
  pages?: string[];
  pinned?: string[];
  /** Called as the query changes, e.g. to search elsewhere. */
  onQueryChange?: (query: string) => void;
  /** Extra groups shown between the pages and the ask row while searching. */
  results?: React.ReactNode;
  /** The `value` of the first item in `results`. */
  firstResult?: string;
  /** Extra groups shown under the pinned pages before anything is typed. */
  resting?: React.ReactNode;
  /** UI strings, for translating the palette. */
  labels?: Partial<CommandLabels>;
} = {}) {
  const labels = { ...LABELS, ...labelOverrides };
  const [query, setQuery] = React.useState("");
  const [asked, setAsked] = React.useState("");
  const words = query.trim();
  // Own matching: cmdk's sorting would move the ask row ahead of the matches.
  const matches = pages.filter((page) =>
    fold(page).includes(fold(words)),
  );
  // The first item is the selected one, also when results come in late, until the user moves:
  // left to itself cmdk stays on the ask row, and Enter would start the agent.
  const first = words ? (matches[0] ?? firstResult ?? "ask-agent") : pinned[0];
  const [moved, setMoved] = React.useState<string | null>(null);
  const move = () => setMoved((was) => was ?? first);

  return (
    <div className="flex flex-col gap-2">
      <Card className="p-0">
        <CardContent className="p-0">
          <Command
            shouldFilter={false}
            value={moved ?? first}
            onValueChange={(value) => setMoved((was) => (was === null ? null : value))}
            onKeyDownCapture={(e) => {
              if (MOVES.includes(e.key) || (e.ctrlKey && "njpk".includes(e.key))) move();
            }}
            onPointerMoveCapture={(e) => {
              if (e.movementX || e.movementY) move();
            }}
          >
            <CommandInput
              placeholder={labels.placeholder}
              value={query}
              onValueChange={(q) => {
                setQuery(q);
                setMoved(null);
                onQueryChange?.(q);
              }}
            />
            <CommandList>
              {words ? (
                <>
                  {matches.length > 0 && (
                    <CommandGroup heading={labels.pages}>
                      {matches.map((page) => (
                        <CommandItem key={page} onSelect={() => onPick?.(page)}>{page}</CommandItem>
                      ))}
                    </CommandGroup>
                  )}
                  {results}
                  <CommandGroup heading={labels.agent}>
                    <CommandItem
                      value="ask-agent"
                      onSelect={() => {
                        setAsked(words);
                        onAsk?.(words);
                        setQuery("");
                      }}
                    >
                      <span className="min-w-0 truncate">
                        {labels.ask(words)}
                      </span>
                    </CommandItem>
                  </CommandGroup>
                </>
              ) : (
                <>
                  <CommandGroup heading={labels.pinned}>
                    {pinned.map((page) => (
                      <CommandItem key={page} onSelect={() => onPick?.(page)}>{page}</CommandItem>
                    ))}
                  </CommandGroup>
                  {resting}
                </>
              )}
            </CommandList>
          </Command>
        </CardContent>
      </Card>
      <p
        role="status"
        className="text-sm wrap-break-word text-muted-foreground"
      >
        {asked && labels.asked(asked)}
      </p>
    </div>
  );
}

export { AskFallbackCommand };
