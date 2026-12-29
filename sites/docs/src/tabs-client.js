// Harmos — SPDX-License-Identifier: Apache-2.0
// Runs in the Browser: Keep Every Language Tab on the Page and Across Visits on One Selection.

function tabs(initial) {
  const page = document.documentElement;
  const KEY = "sdk-language";
  const select = (language) => {
    page.dataset.sdk = language;
    for (const tab of document.querySelectorAll(".sdk-tabs [role=tab]")) {
      const selected = tab.dataset.for.split(" ").includes(language);
      tab.setAttribute("aria-selected", String(selected));
      tab.tabIndex = selected ? 0 : -1;
    }
  };
  const choose = (tab) => {
    // Panels Above Change Height, So Hold the Clicked Tab Where It Is.
    const before = tab.getBoundingClientRect().top;
    select(tab.dataset.sdk);
    window.scrollBy({ top: tab.getBoundingClientRect().top - before, behavior: "instant" });
    try {
      localStorage.setItem(KEY, tab.dataset.sdk);
    } catch {}
  };
  let stored = null;
  try {
    stored = localStorage.getItem(KEY);
  } catch {}
  select(stored ?? initial);
  document.addEventListener("DOMContentLoaded", () => select(page.dataset.sdk));
  document.addEventListener("click", (event) => {
    const tab = event.target.closest?.(".sdk-tabs [role=tab]");
    if (tab) choose(tab);
  });
  document.addEventListener("keydown", (event) => {
    const tab = event.target.closest?.(".sdk-tabs [role=tab]");
    const step = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
    if (!tab || !step) return;
    const all = [...tab.parentElement.children];
    const next = all[(all.indexOf(tab) + step + all.length) % all.length];
    choose(next);
    next.focus();
  });
}
