/* URL routing: /p/{slug}, /p/{slug}/t/{id} and /t/{id}. */

import { LS, state, emit } from "./core.js";

// The project slug in a path; null = none picked, fall back to the first project.
export function parseRoute(pathname = location.pathname) {
  const m = pathname.match(/^\/p\/([a-z][a-z0-9-]*)(?:\/t\/[^/]+)?\/?$/);
  return m ? m[1] : null;
}

// The card id in a path, with or without the project prefix.
export function parseTaskRoute(pathname = location.pathname) {
  const m = pathname.match(/^(?:\/p\/[a-z][a-z0-9-]*)?\/t\/([^/]+)\/?$/);
  return m ? decodeURIComponent(m[1]) : null;
}

export function navigateTo(projectId, { replace = false } = {}) {
  const url = `/p/${projectId}`;
  if (replace) history.replaceState({ projectId }, "", url);
  else history.pushState({ projectId }, "", url);
  state.projectId = projectId;
  localStorage.setItem(LS.LAST_PROJECT, projectId);
}

// Browser back/forward: select the project in the address and let main.js reload.
export function initRouter() {
  window.addEventListener("popstate", () => {
    const next = parseRoute();
    if (next) {
      state.projectId = next;
      emit("route:changed");
    }
  });
}
