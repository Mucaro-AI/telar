// Spanish labels for the TuffUI and Cilo parts, which take their UI strings as props.
// The types come from each component, so a label it adds later shows up as a type error.
import type { AgentComposerLabels } from "@/components/ui/agent-composer"
import type { ContextWindowMeterLabels } from "@/components/ui/context-window-meter"
import type { FileChangesLabels } from "@/components/ui/file-changes"
import type { KeyHintLabels } from "@/components/ui/key-hint"
import type { ModalLabels } from "@/components/ui/modal-sheet"
import type { ModelPickerLabels } from "@/components/ui/model-picker"
import type { PlanEditorLabels } from "@/components/ui/plan-editor"
import type { PopoverLabels } from "@/components/ui/popover-panel"
import type { StreamingMessageLabels } from "@/components/ui/streaming-message"
import type { ToolCallBlockLabels } from "@/components/ui/tool-call-block"
import type { UserMessageLabels } from "@/components/ui/user-message"
import type { UsageSummaryLabels } from "@/components/ui/usage-summary"
import type { CommandLabels } from "@/components/cilo/b-command-12"
import type { SubagentSplitLabels } from "@/components/ui/subagent-split"

const n = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`

const composer: AgentComposerLabels = {
  modes: {
    ask: { label: "Preguntar", hint: "Responde preguntas, no cambia nada" },
    plan: { label: "Planificar", hint: "Redacta un plan para que lo apruebes" },
    act: { label: "Actuar", hint: "Puede editar archivos y ejecutar comandos" },
  },
  mode: "Modo",
  placeholder: "Describe el cambio, @ para añadir archivos, / para comandos",
  followUp: "Añade un seguimiento: el agente lo lee en su siguiente paso",
  message: "Mensaje",
  commands: "Comandos",
  files: "Archivos",
  switchModel: (model) => `Modelo: ${model}. Cambiar de modelo`,
  tokens: (count) => `${count} tokens`,
  totalTokens: (count) => `+ ${count} tokens`,
  queued: (count) => `Sin leer todavía · ${count}`,
  queuedMessages: "Mensajes que el agente aún no ha leído",
  removeQueued: (text) => `Quitar mensaje en cola: ${text}`,
  context: "Contexto",
  remove: (name) => `Quitar ${name}`,
  add: "Añadir",
  addContext: "Añadir contexto",
  agentWorking: "El agente está trabajando",
  working: "Trabajando · lee los mensajes nuevos en su siguiente paso",
  shortcuts: "archivos · / comandos",
  stop: "Detener",
  queue: "Enviar",
  send: "Enviar",
  workingStatus: (queued) => `El agente está trabajando${queued ? `, ${queued} sin leer` : ""}`,
}

const meter: ContextWindowMeterLabels = {
  region: "Ventana de contexto",
  meter: "Uso de la ventana de contexto",
  valueText: (used, limit, percent) => `${used} de ${limit} tokens (${percent})`,
  compact: "Compactar",
  compacting: "Compactando…",
  compactAria: "Compactar el contexto",
  compactingAria: "Compactando el contexto",
  approaching: "Cerca del límite de contexto",
  nearLimit: "Cerca del límite",
  context: "Contexto",
  ofLimit: (limit, percent) => <>de {limit} · {percent} lleno</>,
  warningZone: (left) => `En la zona de aviso: quedan ${left} tokens`,
  tinted: (percent) => `Las celdas tintadas marcan el último ${percent}`,
  pinned: "Fijo",
}

const fileChanges: FileChangesLabels = {
  status: { added: "Añadido", modified: "Modificado", deleted: "Eliminado", renamed: "Renombrado" },
  line: (l) => `Línea ${l}`,
  reverted: "Revertido",
  hunk: (l) => `Líneas desde la ${l}`,
  keepOrRevert: "Conservar o revertir este bloque",
  keep: "Conservar",
  revert: "Revertir",
  added: "Añadido: ",
  removed: "Eliminado: ",
  root: "raíz",
  from: (path) => `desde ${path}`,
  files: "Archivos cambiados",
  region: "Cambios en archivos",
  empty: "No hay cambios que revisar",
  kept: "Bloque conservado",
  revertedStatus: "Bloque revertido",
  applyingStatus: (kept, total) => `Aplicando ${kept} de ${total} bloques`,
  summary: (kept, total, files, roll) => (
    <>
      Aplicando {roll(`${kept} de ${total}`, true)} bloques en {roll(String(files))} {files === 1 ? "archivo" : "archivos"}
    </>
  ),
  discard: "Cerrar",
  apply: "Aplicar",
  applying: "Aplicando…",
}

const keys: KeyHintLabels = {
  command: "Comando",
  control: "Control",
  option: "Opción",
  shift: "Mayúsculas",
  enter: "Intro",
  up: "Arriba",
  down: "Abajo",
  left: "Izquierda",
  right: "Derecha",
  backspace: "Retroceso",
}

const modal: ModalLabels = { close: "Cerrar" }
const popover: PopoverLabels = { close: "Cerrar" }

const picker: ModelPickerLabels = {
  capabilities: { vision: "Visión", tools: "Herramientas", reasoning: "Razonamiento" },
  lacks: (capability) => `Sin ${capability.toLowerCase()}`,
  choose: "Elige un modelo",
  trigger: (model) => `Modelo: ${model ?? "ninguno"}. Cambiar de modelo`,
  search: "Buscar modelos",
  searchPlaceholder: "Busca modelos o capacidades",
  models: "Modelos",
  count: (count) => n(count, "modelo", "modelos"),
  recommended: "Recomendado para esta tarea",
  noMatch: (query) => `Ningún modelo coincide con «${query}».`,
  columns: { speed: "Velocidad", price: "$ / 1M", context: "Contexto" },
  columnsShort: { speed: "Vel.", price: "$/1M", context: "Ctx" },
  thisChat: "Esta conversación",
  usage: (input, output) => `${input} entrada · ${output} salida`,
  summary: (m) => `${m.name} · ${m.speed} tok/s · ${m.input} / ${m.output} por 1M · ${m.context} ctx`,
  pick: "Elige un modelo para comparar.",
  wouldCost: (next, current) => `Esta conversación costaría ${next} en lugar de ${current}.`,
  option: (m) =>
    [
      m.name,
      m.provider,
      m.reason ? `recomendado: ${m.reason}` : "",
      `${m.speed} tokens por segundo`,
      `$${m.input} de entrada, $${m.output} de salida por millón de tokens`,
      `${m.context} de contexto`,
      m.capabilities.join(", "),
      m.missing.length ? `le falta ${m.missing.join(", ")}` : "",
    ]
      .filter(Boolean)
      .join(", "),
}

const plan: PlanEditorLabels = {
  done: "Hecho",
  draft: "Borrador",
  subtitleEditing: "Revísalo antes de que empiece el agente",
  subtitleRunning: "Ejecutando el plan",
  planStepsAria: "Pasos del plan",
  addStep: "Añadir paso",
  stepsUnit: (c) => (c === 1 ? "paso" : "pasos"),
  stepsIn: (c) => `${n(c, "paso", "pasos")} en`,
  stepPrefix: "Paso",
  stepOfTotal: (total) => `de ${total}`,
  tokens: "tokens",
  runPlan: "Ejecutar el plan",
  stop: "Detener",
  movedAnnouncement: (text, index, total) => `${text} movido al paso ${index} de ${total}.`,
  newStepFallback: "paso nuevo",
  thisStepFallback: "este paso",
  reorderAria: (text, index, total) => `Reordenar «${text}», paso ${index} de ${total}. Usa las flechas para moverlo.`,
  includeAria: (text) => `Incluir «${text}»`,
  stepPlaceholder: "Describe el paso",
  stepTextAria: "Texto del paso",
  editAria: (text) => `Editar «${text}»`,
  askBeforeAria: (text) => `Preguntar antes de «${text}»`,
  askFirst: "Preguntar antes",
  auto: "Automático",
  toolCount: (c) => n(c, "herramienta", "herramientas"),
  waitingForGoAhead: "Esperando tu visto bueno.",
  skip: "Omitir",
  approve: "Aprobar",
  statusRunning: "En curso",
  statusWaiting: "Esperando aprobación",
  statusDone: "Hecho",
  statusFailed: "Falló",
  statusSkipped: "Omitido",
  statusPending: "Pendiente",
}

const streaming: StreamingMessageLabels = {
  messageFrom: (model) => `Mensaje de ${model}`,
  responding: "Respondiendo…",
  thinking: "Pensando…",
  thoughtFor: (seconds) => `Pensó durante ${seconds} s`,
  sources: "Fuentes",
  source: (index, title, site) => `Fuente ${index}: ${title} (${site})`,
  interrupted: "Respuesta interrumpida.",
  genericError: "Algo salió mal.",
  retry: "Reintentar",
  regenerate: "Regenerar la respuesta",
  copy: "Copiar el mensaje",
  copied: "Copiado",
  complete: "Respuesta completa",
  failed: "La respuesta falló",
}

const user: Omit<UserMessageLabels, "bytes"> = {
  attachments: "Adjuntos",
  image: "Imagen",
  file: "Archivo",
  edit: "Editar el mensaje",
  copy: "Copiar el mensaje",
  copied: "Copiado",
  cancel: "Cancelar",
  saveAndResend: "Guardar y reenviar",
  sending: "Enviando",
  notSent: "No enviado",
  failed: "Mensaje no enviado",
  retry: "Reintentar",
  sent: "Enviado",
  edited: "Editado",
}

const toolCall: ToolCallBlockLabels = {
  status: { pending: "En cola", running: "En curso", success: "Hecho", error: "Falló", stopped: "Detenido" },
  arguments: "Argumentos",
  result: "Resultado",
  failed: "La llamada a la herramienta falló.",
  retry: "Reintentar",
  copy: (section) => `Copiar ${section.toLowerCase()}`,
  copied: (section) => `${section} copiado`,
  showAll: "Mostrar todo",
  showLess: "Mostrar menos",
}

const command: CommandLabels = {
  placeholder: "Busca o pregunta…",
  pages: "Páginas",
  agent: "Agente",
  pinned: "Fijados",
  ask: (words) => `Preguntar sobre «${words}»`,
  asked: (words) => `Se lo preguntaste al agente: «${words}»`,
}

const subagent: SubagentSplitLabels = {
  accepted: "Aceptado",
  merged: "Combinado",
  needsInputCount: (n) => `${n} ${n === 1 ? "necesita" : "necesitan"} tu respuesta`,
  doneSuffix: "listos",
  subtitle: (lead, n) => `${lead} · ${n} ${n === 1 ? "subagente" : "subagentes"}`,
  splitInto: (lead, n) => `${lead} · dividido en ${n}`,
  subagentsAria: "Subagentes",
  mergedAnswer: "Respuesta combinada",
  pointsCount: (n) => `${n} ${n === 1 ? "punto" : "puntos"}`,
  reportsCount: (n) => `${n} ${n === 1 ? "informe" : "informes"}`,
  mergingReports: (done) => `Combinando ${done} informes…`,
  waitingForSubagents: (remaining, total) => `Esperando a que ${remaining} de ${total} subagentes informen…`,
  fromSourcesSr: (roles) => ` De ${roles.join(" y ")}.`,
  tokens: "tokens",
  discard: "Descartar",
  acceptMerge: "Aceptar la combinación",
  waitingToStart: "Esperando para empezar",
  rerunLane: (role) => `Volver a ejecutar ${role}`,
  openLane: (role) => `Abrir ${role}`,
  laneProgressAria: (role) => `Progreso de ${role}`,
  statusQueued: "En cola",
  statusRunning: "En curso",
  statusNeedsInput: "Necesita respuesta",
  statusDone: "Listo",
  statusFailed: "Falló",
}

const usage: UsageSummaryLabels = {
  title: "Uso",
  subtitle: (days, tokens) => (
    <>
      Últimos {days} días · {tokens} tokens
    </>
  ),
  up: "Sube",
  down: "Baja",
  vsPrevious: (percent) => <>{percent} frente al anterior</>,
  chart: "Coste diario por modelo. Usa las flechas para cambiar de día.",
  tokens: (tokens) => `${tokens} tokens`,
  overBudget: "Por encima del presupuesto",
  closeToBudget: "Cerca del presupuesto",
  budget: "Presupuesto mensual",
  budgetUsed: "Presupuesto usado",
  budgetValue: (spent, limit, percent) => `${spent} de ${limit} (${percent})`,
  budgetWarning: (percent) => `${percent} del presupuesto usado`,
}

export const esUi = { composer, meter, fileChanges, keys, modal, popover, picker, plan, streaming, user, toolCall, command, subagent, usage }
