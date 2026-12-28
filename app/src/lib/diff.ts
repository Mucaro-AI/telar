import type { DiffHunk, DiffLine } from "@/components/ui/file-changes"

/** What changed between two texts, line by line (longest common subsequence), so an
 *  edit's unchanged lines show as context instead of as removed and added again. */
export function diffLines(a: string[], b: string[]): DiffLine[] {
  const as = (type: DiffLine["type"], ls: string[]) => ls.map((text): DiffLine => ({ type, text }))
  let head = 0, tail = 0
  while (head < a.length && head < b.length && a[head] === b[head]) head++
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++
  const x = a.slice(head, a.length - tail), y = b.slice(head, b.length - tail)
  const mid: DiffLine[] = []
  let i = 0, j = 0
  // ponytail: the table is quadratic, so past 4M cells the middle shows as all removed, then
  // all added; use Myers' algorithm if edits ever get that big.
  if (x.length * y.length <= 4_000_000) {
    const w = y.length + 1
    const common = new Uint32Array((x.length + 1) * w) // of x from i and y from j
    for (let p = x.length - 1; p >= 0; p--)
      for (let q = y.length - 1; q >= 0; q--)
        common[p * w + q] = x[p] === y[q] ? common[(p + 1) * w + q + 1] + 1 : Math.max(common[(p + 1) * w + q], common[p * w + q + 1])
    while (i < x.length && j < y.length) {
      if (x[i] === y[j]) {
        mid.push({ type: "context", text: x[i++] })
        j++
      } else if (common[(i + 1) * w + j] >= common[i * w + j + 1]) mid.push({ type: "remove", text: x[i++] })
      else mid.push({ type: "add", text: y[j++] })
    }
  }
  return [...as("context", a.slice(0, head)), ...mid, ...as("remove", x.slice(i)), ...as("add", y.slice(j)), ...as("context", a.slice(a.length - tail))]
}

/** The changed parts of two whole files, each with a few unchanged lines around it. */
export function diffHunks(a: string, b: string, around = 3): DiffHunk[] {
  const lines = diffLines(a.trimEnd().split("\n"), b.trimEnd().split("\n"))
  const near = lines.map((_, i) => lines.slice(Math.max(0, i - around), i + around + 1).some((l) => l.type !== "context"))
  const out: DiffHunk[] = []
  let was = 1, is = 1
  lines.forEach((l, i) => {
    if (near[i]) {
      if (!near[i - 1]) out.push({ id: `h${i}`, oldStart: was, newStart: is, lines: [] })
      out[out.length - 1].lines.push(l)
    }
    if (l.type !== "add") was++
    if (l.type !== "remove") is++
  })
  return out
}
