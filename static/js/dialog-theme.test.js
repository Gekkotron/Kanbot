// Popups follow the theme (T-521): in the dark theme every dialog takes a dark surface
// that matches the theme style, readable at WCAG AA; the light theme keeps white sheets.
// Settings is grouped into titled sections. Static checks of the CSS and the assembled page.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const css = (name) => read(`../css/${name}`).replace(/\/\*[\s\S]*?\*\//g, "");
// The page as the server serves it: index.html with each `<!-- include partials/… -->` line
// replaced by that file (src/api/pages.rs).
const html = read("../index.html").replace(
  /^[ \t]*<!-- include ([\w./-]+) -->[ \t]*$/gm,
  (_, path) => read(`../${path}`).replace(/\n$/, ""),
);

// Declarations of every rule whose selector list contains `selector` exactly.
function decls(text, selector) {
  const out = {};
  for (const m of text.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const sels = m[1].split(",").map((s) => s.trim().replace(/\s+/g, " "));
    if (!sels.includes(selector)) continue;
    for (const d of m[2].split(";")) {
      const i = d.indexOf(":");
      if (i > 0) out[d.slice(0, i).trim()] = d.slice(i + 1).trim();
    }
  }
  return out;
}

function luminance(hex) {
  const [r, g, b] = hex.slice(1).match(/../g).map((c) => {
    const v = parseInt(c, 16) / 255;
    return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrast(a, b) {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

const dialogs = css("dialogs.css");
const DARK = ':root:not([data-theme="light"])';
const SURFACE = ["--card-bg", "--card-bg-2", "--card-line", "--card-line-strong", "--text", "--muted", "--field-bg", "--ink"];
const HEX = /^#[0-9a-fA-F]{6}$/;
// task-rail.css colours picked for the white sheet; each needs a dark-popup override.
const WORKER_COLOURS = [
  "worker__state--working", "worker__state--question", "worker__state--approval",
  "worker__ci--success", "worker__ci--failure", "worker__ci--pending", "worker__stale",
];

// The popup surface in force for a profile: the dark standard one, then the profile's own.
function surface(profile) {
  const base = decls(dialogs, `${DARK} .modal__panel`);
  if (profile === "standard") return base;
  return { ...base, ...decls(dialogs, `${DARK}[data-profile="${profile}"] .modal__panel`) };
}

test("the contrast helper agrees with known WCAG ratios", () => {
  assert.equal(Math.round(contrast("#000000", "#FFFFFF")), 21);
  assert.equal(contrast("#777777", "#777777"), 1);
});

for (const profile of ["standard", "cyberpunk", "horizon"]) {
  test(`${profile}: dark popups get a dark, readable surface`, () => {
    const s = surface(profile);
    for (const v of SURFACE) assert.ok(s[v], `${profile} popup sets ${v}`);
    for (const v of ["--card-bg", "--card-bg-2", "--field-bg", "--text", "--muted", "--ink"]) {
      assert.match(s[v], HEX, `${profile} ${v} is a #RRGGBB colour`);
    }
    assert.ok(luminance(s["--card-bg"]) < 0.06, `${profile} popup background is dark`);
    for (const bg of ["--card-bg", "--card-bg-2", "--field-bg"]) {
      for (const fg of ["--text", "--muted"]) {
        const r = contrast(s[fg], s[bg]);
        assert.ok(r >= 4.5, `${profile} ${fg} on ${bg} is ${r.toFixed(2)}:1, under AA`);
      }
    }
  });

  test(`${profile}: worker states and CI read at AA on the dark popup`, () => {
    const s = surface(profile);
    for (const cls of WORKER_COLOURS) {
      const color = decls(dialogs, `${DARK} .modal__panel .${cls}`).color;
      assert.match(color ?? "", HEX, `${cls} has a dark-theme #RRGGBB colour`);
      for (const bg of ["--card-bg", "--card-bg-2"]) {
        const r = contrast(color, s[bg]);
        assert.ok(r >= 4.5, `${profile} .${cls} on ${bg} is ${r.toFixed(2)}:1, under AA`);
      }
    }
  });

  // task-detail.css colours #m-priority with these; base.css picks them for the white sheet.
  test(`${profile}: the task popup's priority colours read at AA on the dark popup`, () => {
    const s = surface(profile);
    for (const v of ["--prio-crit", "--prio-high", "--prio-low"]) {
      assert.match(s[v] ?? "", HEX, `${profile} popup sets ${v} to a #RRGGBB colour`);
      for (const bg of ["--card-bg", "--card-bg-2", "--field-bg"]) {
        const r = contrast(s[v], s[bg]);
        assert.ok(r >= 4.5, `${profile} ${v} on ${bg} is ${r.toFixed(2)}:1, under AA`);
      }
    }
  });

  if (profile !== "standard") {
    test(`${profile}: the dark task sheet drops its light profile background`, () => {
      const td = decls(dialogs, `${DARK}[data-profile="${profile}"] .modal--task .td`);
      assert.match(td.background ?? "", /var\(--card-bg/, `${profile} task sheet uses the surface`);
    });
  }
}

test("the light theme keeps its white popups", () => {
  for (const m of dialogs.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (!m[1].includes(".modal__panel") || !/--card-bg\s*:/.test(m[2])) continue;
    assert.ok(m[1].includes(DARK), `a popup surface rule outside the dark theme: ${m[1].trim()}`);
  }
  assert.equal(decls(css("base.css"), ":root")["--card-bg"], "#FFFFFF");
});

test("popup colours that assumed a white sheet follow the surface", () => {
  for (const name of ["task-detail.css", "task-rail.css"]) {
    const text = css(name);
    assert.doesNotMatch(text, /color-mix\([^)]*#0F1F3D\)/, `${name}: status ink uses var(--ink)`);
    assert.doesNotMatch(text, /rgba\(15, 31, 61, 0\.24\)/, `${name}: hover border uses --card-line-strong`);
  }
  assert.match(css("modal-forms.css"), /background:\s*var\(--field-bg\)/, "inputs use --field-bg");
});

test("dialogs.css loads after the other popup sheets", () => {
  const links = [...html.matchAll(/href="\/static\/css\/([\w-]+)\.css/g)].map((m) => m[1]);
  const at = links.indexOf("dialogs");
  assert.ok(at >= 0, "index.html links dialogs.css");
  for (const before of ["modal-forms", "profiles", "task-detail", "task-rail", "stats"]) {
    assert.ok(links.indexOf(before) < at, `${before}.css comes before dialogs.css`);
  }
});

// The Settings dialog's markup, from its opening div to the next dialog comment.
const settings = html.slice(html.indexOf('id="settings-modal"'), html.indexOf("<!-- ========== Project modal"));

test("settings is grouped into titled sections", () => {
  const titles = [...settings.matchAll(/<h3 class="settings-section__title"[^>]*>([^<]+)<\/h3>/g)]
    .map((m) => m[1].trim());
  assert.deepEqual(titles, ["Appearance", "Agents", "Workers", "Review", "Usage", "Autopilot", "Phone access", "Maintenance"]);
  assert.equal((settings.match(/<section class="settings-section"/g) || []).length, 8);
});

test("settings keeps every control the scripts and the contract use", () => {
  const ids = [
    "s-profile", "btn-settings-snapshot", "s-update", "btn-update", "s-update-source",
    "s-update-progress", "s-max-total", "s-max-per-project", "s-max-reviewers", "s-max-load",
    "s-usage-hold-5h", "s-usage-hold-week", "s-usage-pace", "s-usage-line", "s-dictation",
    "s-dictation-lang", "s-dictation-support", "s-dictation-local", "s-dictation-local-text",
    "btn-dictation-download", "s-autopilot", "s-autopilot-enabled", "s-autopilot-sync",
    "s-autopilot-sync-text", "s-autopilot-dispatch", "s-autopilot-dispatch-text",
    "s-autopilot-error", "btn-autopilot-run", "btn-save-settings", "s-update-behind",
    "s-update-held", "s-auto-update", "s-review", "s-reviewer", "s-reviewer-model",
    "s-reviewer-models", "s-fixer", "s-fixer-model", "s-fixer-models", "s-fallback",
    "s-groq-key", "btn-groq-clear", "s-nvidia-key", "btn-nvidia-clear", "s-phone",
    "s-phone-enabled", "s-phone-on", "s-phone-qr", "s-phone-url", "btn-phone-copy",
    "s-phone-where", "btn-phone-disconnect", "s-phone-error",
  ];
  for (const id of ids) {
    assert.equal(html.split(`id="${id}"`).length - 1, 1, `#${id} appears once`);
    assert.ok(settings.includes(`id="${id}"`), `#${id} is in the settings dialog`);
  }
  for (const text of [
    "Hold new work above load", "Hold new work at 5-hour usage (%)",
    "Hold new work at weekly usage (%)",
    "Pace the agents so the usage lands on the hold at the reset",
  ]) assert.ok(settings.includes(text), `label "${text}" kept`);
  // Checkbox labels read as sentences, not as the uppercase field captions.
  assert.match(settings, /<label class="field__check">\s*<input type="checkbox" id="s-usage-pace"/);
});
