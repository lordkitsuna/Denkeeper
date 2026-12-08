// sonarr-rs web UI: the few things plain HTML can't do (D5, D29).
"use strict";

(function () {
  const root = document.documentElement;

  // Theme: "light", "dark", or unset to follow the system.
  function storedTheme() {
    try {
      return localStorage.getItem("sonarr-rs-theme");
    } catch {
      return null;
    }
  }
  function applyTheme(theme) {
    if (theme === "light" || theme === "dark") {
      root.dataset.theme = theme;
    } else {
      delete root.dataset.theme;
    }
  }
  applyTheme(storedTheme());

  document.addEventListener("DOMContentLoaded", function () {
    const themeButton = document.getElementById("theme-toggle");
    if (themeButton) {
      themeButton.addEventListener("click", function () {
        const dark = root.dataset.theme
          ? root.dataset.theme === "dark"
          : window.matchMedia("(prefers-color-scheme: dark)").matches;
        const next = dark ? "light" : "dark";
        applyTheme(next);
        try {
          localStorage.setItem("sonarr-rs-theme", next);
        } catch {
          // Private windows may refuse storage; the choice lasts this page.
        }
      });
    }

    const sidebarButton = document.getElementById("sidebar-toggle");
    if (sidebarButton) {
      sidebarButton.addEventListener("click", function () {
        document.body.classList.toggle("sidebar-open");
      });
    }

    // The header search filters the series table as you type; submitting
    // still works without script.
    const search = document.querySelector(".series-search input");
    const table = document.getElementById("series-table");
    if (search && table) {
      search.addEventListener("input", function () {
        const term = search.value.trim().toLowerCase();
        for (const row of table.tBodies[0].rows) {
          row.hidden = term !== "" && !row.dataset.title.includes(term);
        }
      });
    }
  });
})();
