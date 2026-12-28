import { day, escapeHtml, initials, price, slug } from "./text.js";

const row = (cells) => `<tr>${cells.map((c) => `<td>${c}</td>`).join("")}</tr>`;

export function productRow(product) {
  return row([
    `<a name="${slug(product.name)}" title="${escapeHtml(product.note)}">${escapeHtml(product.name)}</a>`,
    price(product.cents),
  ]);
}

export function orderRow(order) {
  return row([order.id, day(order.placed), initials(order.handledBy), price(order.cents)]);
}
