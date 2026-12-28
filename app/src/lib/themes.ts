// Themes are data: a handful of colours per theme, and every app token is derived from them.
// Night is the stylesheet's own `.dark` palette, so it has no colours here.

export type Theme = {
  id: string
  name: string
  group: "Telar" | "Palettes" | "Editors"
  /** page, cards, text, main accent, second accent */
  bg?: string
  surface?: string
  fg?: string
  brand?: string
  accent?: string
  positive?: string
  negative?: string
  warning?: string
}

const t = (group: Theme["group"], id: string, name: string, c: Omit<Theme, "id" | "name" | "group"> = {}): Theme => ({ id, name, group, ...c })

export const THEMES: Theme[] = [
  // Telar's own
  t("Telar", "night", "Night"),
  t("Telar", "ember", "Ember", { bg: "#0c0e1c", surface: "#151829", fg: "#eceef2", brand: "#ff8a5c", accent: "#ffd0a8" }),
  t("Telar", "tide", "Tide", { bg: "#0c0e1c", surface: "#151829", fg: "#eceef2", brand: "#3fc8c0", accent: "#b5f2ea" }),
  t("Telar", "orchid", "Orchid", { bg: "#0c0e1c", surface: "#151829", fg: "#eceef2", brand: "#b48cff", accent: "#f0c8ff" }),

  // "12 unexpected palettes" by Adrien Ninet
  t("Palettes", "velvet", "Velvet", { bg: "#120a14", surface: "#1e1222", fg: "#f6eaf1", brand: "#c8407a", accent: "#e7b7d4" }),
  t("Palettes", "matcha", "Matcha", { bg: "#f2f4e8", surface: "#fbfcf5", fg: "#1b2414", brand: "#4f7a2e", accent: "#d98e3b" }),
  t("Palettes", "indigo", "Indigo", { bg: "#0a1026", surface: "#121a3a", fg: "#e9edff", brand: "#3d6bff", accent: "#ff8a5c" }),
  t("Palettes", "sorbet", "Sorbet", { bg: "#fff1ea", surface: "#fffbf8", fg: "#2b1420", brand: "#e23e68", accent: "#7c5cff" }),
  t("Palettes", "lagoon", "Lagoon", { bg: "#04181b", surface: "#0a262b", fg: "#e4f6f4", brand: "#17b8a6", accent: "#f4c95d" }),
  t("Palettes", "lilac", "Lilac", { bg: "#f3effa", surface: "#fcfaff", fg: "#1f1730", brand: "#7a4fc4", accent: "#8fb02e" }),
  t("Palettes", "crimson", "Crimson", { bg: "#160709", surface: "#251012", fg: "#fbecee", brand: "#e8263c", accent: "#f2d7b6" }),
  t("Palettes", "sand", "Sand", { bg: "#f6efe3", surface: "#fffbf3", fg: "#241b12", brand: "#b5652d", accent: "#2f5d62" }),
  t("Palettes", "nebula", "Nebula", { bg: "#0e0a1f", surface: "#191233", fg: "#efeaff", brand: "#8b5cf6", accent: "#3ee6c1" }),
  t("Palettes", "citrus", "Citrus", { bg: "#fff9e3", surface: "#fffef6", fg: "#2a2110", brand: "#d9720b", accent: "#2e7d5b" }),
  t("Palettes", "glacier", "Glacier", { bg: "#e8f0f6", surface: "#f8fbfd", fg: "#0f1e2b", brand: "#1e6fa8", accent: "#e2554f" }),
  t("Palettes", "copper", "Copper", { bg: "#14100c", surface: "#211a14", fg: "#f5ede4", brand: "#d07a45", accent: "#6fb7a7" }),

  // Popular editor themes (their published palettes)
  t("Editors", "vscode-dark", "VS Code Dark Modern", { bg: "#181818", surface: "#1f1f1f", fg: "#cccccc", brand: "#0078d4", accent: "#4fc1ff", positive: "#73c991", negative: "#f85149", warning: "#cca700" }),
  t("Editors", "vscode-light", "VS Code Light Modern", { bg: "#f8f8f8", surface: "#ffffff", fg: "#3b3b3b", brand: "#005fb8", accent: "#8a3ffc", positive: "#2d7d46", negative: "#c72e0f", warning: "#9a6700" }),
  t("Editors", "github-dark", "GitHub Dark", { bg: "#0d1117", surface: "#161b22", fg: "#e6edf3", brand: "#2f81f7", accent: "#a371f7", positive: "#3fb950", negative: "#f85149", warning: "#d29922" }),
  t("Editors", "github-light", "GitHub Light", { bg: "#f6f8fa", surface: "#ffffff", fg: "#1f2328", brand: "#0969da", accent: "#8250df", positive: "#1a7f37", negative: "#cf222e", warning: "#9a6700" }),
  t("Editors", "one-dark", "One Dark Pro", { bg: "#21252b", surface: "#282c34", fg: "#abb2bf", brand: "#61afef", accent: "#c678dd", positive: "#98c379", negative: "#e06c75", warning: "#e5c07b" }),
  t("Editors", "dracula", "Dracula", { bg: "#21222c", surface: "#282a36", fg: "#f8f8f2", brand: "#bd93f9", accent: "#ff79c6", positive: "#50fa7b", negative: "#ff5555", warning: "#ffb86c" }),
  t("Editors", "monokai", "Monokai", { bg: "#1e1f1c", surface: "#272822", fg: "#f8f8f2", brand: "#a6e22e", accent: "#f92672", positive: "#a6e22e", negative: "#f92672", warning: "#e6db74" }),
  t("Editors", "tokyo-night", "Tokyo Night", { bg: "#16161e", surface: "#1a1b26", fg: "#c0caf5", brand: "#7aa2f7", accent: "#bb9af7", positive: "#9ece6a", negative: "#f7768e", warning: "#e0af68" }),
  t("Editors", "catppuccin-mocha", "Catppuccin Mocha", { bg: "#181825", surface: "#1e1e2e", fg: "#cdd6f4", brand: "#cba6f7", accent: "#89b4fa", positive: "#a6e3a1", negative: "#f38ba8", warning: "#f9e2af" }),
  t("Editors", "catppuccin-latte", "Catppuccin Latte", { bg: "#e6e9ef", surface: "#eff1f5", fg: "#4c4f69", brand: "#8839ef", accent: "#1e66f5", positive: "#40a02b", negative: "#d20f39", warning: "#df8e1d" }),
  t("Editors", "nord", "Nord", { bg: "#2e3440", surface: "#3b4252", fg: "#eceff4", brand: "#88c0d0", accent: "#81a1c1", positive: "#a3be8c", negative: "#bf616a", warning: "#ebcb8b" }),
  t("Editors", "gruvbox-dark", "Gruvbox Dark", { bg: "#1d2021", surface: "#282828", fg: "#ebdbb2", brand: "#fe8019", accent: "#83a598", positive: "#b8bb26", negative: "#fb4934", warning: "#fabd2f" }),
  t("Editors", "gruvbox-light", "Gruvbox Light", { bg: "#f2e5bc", surface: "#fbf1c7", fg: "#3c3836", brand: "#af3a03", accent: "#076678", positive: "#79740e", negative: "#9d0006", warning: "#b57614" }),
  t("Editors", "solarized-dark", "Solarized Dark", { bg: "#002b36", surface: "#073642", fg: "#93a1a1", brand: "#268bd2", accent: "#2aa198", positive: "#859900", negative: "#dc322f", warning: "#b58900" }),
  t("Editors", "solarized-light", "Solarized Light", { bg: "#f5efdc", surface: "#fdf6e3", fg: "#586e75", brand: "#268bd2", accent: "#d33682", positive: "#859900", negative: "#dc322f", warning: "#b58900" }),
  t("Editors", "rose-pine", "Rosé Pine", { bg: "#191724", surface: "#1f1d2e", fg: "#e0def4", brand: "#c4a7e7", accent: "#ebbcba", positive: "#9ccfd8", negative: "#eb6f92", warning: "#f6c177" }),
  t("Editors", "rose-pine-dawn", "Rosé Pine Dawn", { bg: "#f2e9e1", surface: "#fffaf3", fg: "#575279", brand: "#907aa9", accent: "#d7827e", positive: "#56949f", negative: "#b4637a", warning: "#ea9d34" }),
  t("Editors", "night-owl", "Night Owl", { bg: "#011627", surface: "#0b2942", fg: "#d6deeb", brand: "#82aaff", accent: "#c792ea", positive: "#addb67", negative: "#ef5350", warning: "#ecc48d" }),
  t("Editors", "ayu-dark", "Ayu Dark", { bg: "#0b0e14", surface: "#0f131a", fg: "#bfbdb6", brand: "#e6b450", accent: "#39bae6", positive: "#7fd962", negative: "#d95757", warning: "#ffb454" }),
  t("Editors", "everforest", "Everforest", { bg: "#272e33", surface: "#2d353b", fg: "#d3c6aa", brand: "#a7c080", accent: "#7fbbb3", positive: "#a7c080", negative: "#e67e80", warning: "#dbbc7f" }),
  t("Editors", "kanagawa", "Kanagawa", { bg: "#16161d", surface: "#1f1f28", fg: "#dcd7ba", brand: "#7e9cd8", accent: "#957fb8", positive: "#98bb6c", negative: "#c34043", warning: "#e6c384" }),
]

// ---------- colour maths ----------
const rgb = (hex: string) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
const lum = (hex: string) => {
  const [r, g, b] = rgb(hex).map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}
export const contrast = (a: string, b: string) => {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p)
  return (x + 0.05) / (y + 0.05)
}
export const isDark = (th: Theme) => !th.bg || lum(th.bg) < 0.2

// CSS's color-mix(in oklab, …), worked out here for opaque colours so contrast can be measured.
const linear = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4)
const gamma = (c: number) => (c <= 0.0031308 ? c * 12.92 : 1.055 * c ** (1 / 2.4) - 0.055)
const toLab = (hex: string) => {
  const [r, g, b] = rgb(hex).map(linear)
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b)
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b)
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b)
  return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s]
}
const fromLab = ([L, A, B]: number[]) => {
  const l = (L + 0.3963377774 * A + 0.2158037573 * B) ** 3
  const m = (L - 0.1055613458 * A - 0.0638541728 * B) ** 3
  const s = (L - 0.0894841775 * A - 1.291485548 * B) ** 3
  const out = [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s]
  return "#" + out.map((c) => Math.round(Math.min(1, Math.max(0, gamma(c))) * 255).toString(16).padStart(2, "0")).join("")
}
const mix = (a: string, b: string, pct: number) => {
  if (b === "transparent") return `color-mix(in oklab, ${a} ${pct}%, transparent)`
  const [x, y] = [toLab(a), toLab(b)]
  return fromLab(x.map((v, i) => (v * pct + y[i] * (100 - pct)) / 100))
}
/** `colour` with its lightness moved toward the text colour's, only as far as it takes to read
 *  (4.5:1) on every one of `grounds`; the hue stays, so an error is still red. A ground the
 *  text colour itself can't be read on doesn't count. */
const readable = (colour: string, fg: string, grounds: string[]) => {
  const on = grounds.filter((g) => contrast(fg, g) >= 4.5)
  const [[L, A, B], [to]] = [toLab(colour), toLab(fg)]
  // Past the text colour's own lightness when a strong hue needs it.
  for (let pct = 0; pct <= 200; pct += 2) {
    const c = pct ? fromLab([L + ((to - L) * pct) / 100, A, B]) : colour
    if (on.every((g) => contrast(c, g) >= 4.5)) return c
  }
  return fg
}
const swatchOf = (th: Theme) => `linear-gradient(135deg, ${th.brand ?? "#5a8bff"}, ${th.accent ?? "#b8ccff"})`
export const swatch = swatchOf

/** Every CSS variable the app reads, derived from the theme's few colours. Empty for Night. */
export function themeVars(th: Theme): Record<string, string> {
  if (!th.bg || !th.surface || !th.fg || !th.brand || !th.accent) return {}
  const dark = isDark(th)
  const { bg, surface, fg, brand, accent } = th
  // Text on the brand colour: whichever of the page or text colour reads better on it.
  const onBrand = contrast(brand, bg) >= contrast(brand, fg) ? bg : fg
  // In dark themes depth goes lighter; in light themes "raised" is a deeper tint of the page.
  const raised = dark ? mix(fg, surface, 7) : mix(fg, bg, 6)
  const inset = dark ? mix(surface, bg, 45) : mix(fg, bg, 3)
  const sidebar = dark ? mix(bg, "#000000", 75) : mix(fg, bg, 5)
  // Status colours and quiet text are read as text on all of these.
  const text = (colour: string) => readable(colour, fg, [bg, surface, raised, inset, sidebar])
  const positive = text(th.positive ?? (dark ? "#6ad18a" : "#2f7d32"))
  const negative = text(th.negative ?? (dark ? "#fb817a" : "#c2453a"))
  const warning = text(th.warning ?? (dark ? "#f5b75b" : "#b8651a"))
  return {
    "color-scheme": dark ? "dark" : "light",
    "--background": bg,
    "--foreground": fg,
    "--card": surface,
    "--card-foreground": fg,
    "--popover": dark ? raised : surface,
    "--popover-foreground": fg,
    "--primary": brand,
    "--primary-foreground": onBrand,
    "--secondary": raised,
    "--secondary-foreground": fg,
    "--muted": raised,
    "--muted-foreground": text(mix(fg, bg, dark ? 62 : 66)),
    "--accent": raised,
    "--accent-foreground": fg,
    "--destructive": negative,
    "--border": mix(fg, "transparent", dark ? 8 : 10),
    "--input": mix(fg, "transparent", dark ? 11 : 14),
    "--ring": brand,
    "--chart-1": brand,
    "--chart-2": accent,
    "--chart-3": positive,
    "--chart-4": warning,
    "--chart-5": mix(brand, fg, 45),
    "--sidebar": sidebar,
    "--sidebar-foreground": mix(fg, bg, 88),
    "--sidebar-primary": brand,
    "--sidebar-primary-foreground": onBrand,
    "--sidebar-accent": dark ? surface : mix(fg, bg, 9),
    "--sidebar-accent-foreground": fg,
    "--sidebar-ring": brand,
    "--surface": surface,
    "--surface-inset": inset,
    "--surface-raised": raised,
    "--brand": brand,
    "--brand-foreground": onBrand,
    "--positive": positive,
    "--negative": negative,
    "--warning": warning,
    "--button": `linear-gradient(0deg, ${mix(brand, "#000000", 88)} 0%, ${mix(brand, "#ffffff", 90)} 100%)`,
    "--button-hover": `linear-gradient(0deg, ${brand} 0%, ${mix(brand, "#ffffff", 82)} 100%)`,
    "--button-foreground": onBrand,
    "--button-edge": "rgba(255, 255, 255, 0.25)",
    "--button-shadow": dark ? "0 2px 2px 0 rgba(0, 0, 0, 0.25)" : `0 1px 2px 0 ${mix(fg, "transparent", 18)}`,
    "--button-secondary": dark ? `linear-gradient(180deg, ${raised} 0%, ${mix(fg, surface, 11)} 100%)` : `linear-gradient(180deg, ${surface} 0%, ${inset} 100%)`,
    "--button-secondary-hover": dark ? `linear-gradient(180deg, ${mix(fg, surface, 11)} 0%, ${mix(fg, surface, 15)} 100%)` : `linear-gradient(180deg, #fff 0%, ${raised} 100%)`,
    "--scrollbar": mix(fg, bg, 20),
    "--aura-1": mix(brand, "#000000", 70),
    "--aura-2": brand,
    "--aura-3": accent,
  }
}

const KEYS = Object.keys(themeVars(THEMES.find((x) => x.id === "matcha")!))

/** Put a theme on <html>, where both the app and its portals (menus, dialogs) inherit it. */
export function applyTheme(id: string) {
  const th = THEMES.find((x) => x.id === id) ?? THEMES[0]
  const root = document.documentElement
  KEYS.forEach((k) => root.style.removeProperty(k))
  Object.entries(themeVars(th)).forEach(([k, v]) => root.style.setProperty(k, v))
  root.classList.toggle("dark", isDark(th))
  root.classList.toggle("light", !isDark(th))
  root.dataset.theme = th.id
  return th
}

// ---------- Border Beam colour ----------
// Beam ships colour families, not custom colours. Pick the family nearest the target hue, then
// rotate it the rest of the way with its --beam-hue-base variable so it lands on the theme's colour.
const FAMILY_HUE = { sunset: 22, gold: 45, forest: 150, ice: 192, ocean: 232, candy: 322 } as const
export type BeamFamily = keyof typeof FAMILY_HUE | "mono"

function hsl(hex: string) {
  const [r, g, b] = rgb(hex)
  const max = Math.max(r, g, b), min = Math.min(r, g, b), d = max - min
  const l = (max + min) / 2
  const s = d === 0 ? 0 : d / (1 - Math.abs(2 * l - 1))
  let h = 0
  if (d) h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4
  return { h: (h * 60 + 360) % 360, s }
}

export function beamColour(hex: string): { family: BeamFamily; hueBase: number } {
  const { h, s } = hsl(hex)
  if (s < 0.12) return { family: "mono", hueBase: 0 }
  const gap = (a: number) => ((h - a + 540) % 360) - 180 // signed shortest angle
  const [family, at] = Object.entries(FAMILY_HUE).sort((a, b) => Math.abs(gap(a[1])) - Math.abs(gap(b[1])))[0]
  return { family: family as BeamFamily, hueBase: Math.round(gap(at)) }
}

export const themeById = (id: string) => THEMES.find((x) => x.id === id) ?? THEMES[0]
