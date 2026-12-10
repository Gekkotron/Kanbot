/* The load hold: while the machine is overloaded, new workers and queued reviews wait
   (GET /api/agents `hold`). Pure text helpers for the Agents button, its panel and the
   queued review. */

const num = (n) => String(Math.round(n * 10) / 10);

export function holdTitle(hold) {
  return hold ? `New workers and reviews wait: ${hold.text}` : "";
}

export function holdNotice(hold) {
  if (!hold) return "";
  return `${hold.text}. New workers and queued reviews start once the load is below ` +
    `${num(hold.resume_below)}; running ones go on.`;
}

export function holdQueuedHint(hold) {
  return hold ? `Review queued, ${hold.text}` : "";
}
