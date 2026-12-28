import { day, escapeHtml, plural, price, shorten, slug } from "./text.js";

/** The card of a product in the shop. */
export function productCard(product) {
  const name = escapeHtml(product.name);
  return [
    `<a class="card" href="/p/${product.id}-${slug(product.name)}" title="${name}">`,
    `  <h3>${escapeHtml(shorten(product.name, 24))}</h3>`,
    `  <p>${price(product.cents)}, ${plural(product.reviews, "review")}</p>`,
    product.expected ? `  <p>Expected ${day(product.expected)}</p>` : null,
    `</a>`,
  ]
    .filter((line) => line !== null)
    .join("\n");
}
