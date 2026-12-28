// Images on their way into a message. The core checks what they really are, by their bytes;
// the checks here only save a round trip.
import { t } from "@/lib/i18n"

/** An image as the UI has it; `url` is a `data:` URL. */
export type Picture = { id: string; name: string; url: string }

/** The formats models take (core/src/image.rs has the same list and limits). */
export const FORMATS = "image/png,image/jpeg,image/webp,image/gif"
const MAX_BYTES = 7_500_000
const MAX_COUNT = 20

type Named = { name: string; type: string; size: number }

/** The files of `files` that can join `have` images, and why the others can't. */
export function pickable<F extends Named>(files: F[], have: number): { ok: F[]; error: string | null } {
  const images = files.filter((f) => FORMATS.split(",").includes(f.type))
  const small = images.filter((f) => f.size <= MAX_BYTES)
  const ok = small.slice(0, Math.max(0, MAX_COUNT - have))
  const error =
    images.length < files.length ? t("Only PNG, JPEG, WebP and GIF images can be added.")
    : small.length < images.length ? t("An image can have up to {n} MB.", { n: MAX_BYTES / 1e6 })
    : ok.length < small.length ? t("A message can have up to {n} images.", { n: MAX_COUNT })
    : null
  return { ok, error }
}

/** The images a paste brings, unless it brings text: office programs copy both, and the text
 *  is what was meant. */
export function pasted(d: { files: ArrayLike<File>; getData: (type: string) => string }): File[] {
  return d.getData("text/plain") ? [] : Array.from(d.files).filter((f) => f.type.startsWith("image/"))
}

const urlOf = (file: Blob) =>
  new Promise<string>((ok, no) => {
    const r = new FileReader()
    r.onload = () => ok(String(r.result))
    r.onerror = () => no(r.error)
    r.readAsDataURL(file)
  })

export const toPicture = async (f: File): Promise<Picture> => ({ id: crypto.randomUUID(), name: f.name || t("Image"), url: await urlOf(f) })
