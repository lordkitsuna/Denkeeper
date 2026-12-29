// Denkeeper web UI: the few things plain HTML can't do (D5, D29).
"use strict";

(function () {
  document.addEventListener("DOMContentLoaded", function () {
    const sidebarButton = document.getElementById("sidebar-toggle");
    if (sidebarButton) {
      sidebarButton.addEventListener("click", function () {
        document.body.classList.toggle("sidebar-open");
      });
    }

    // One stream of /events per page, opened only when something on the
    // page listens to it.
    const base = document.body.dataset.base || "";
    let stream = null;
    const listen = function (names, handler) {
      if (!window.EventSource) {
        return;
      }
      if (stream === null) {
        stream = new EventSource(base + "/events");
      }
      for (const name of names) {
        stream.addEventListener(name, handler);
      }
    };

    // Live sections: a `data-live` block is fetched again when the server
    // announces its topic on /events, at most every half second (so a
    // steady stream of changes still shows; skipped while a menu in it is
    // open or one of its fields is in use, so a half-filled form isn't
    // swept away), and every `data-live-every` seconds as well, for a page
    // whose words age (an import that stopped moving).
    const live = document.querySelector("[data-live]");
    if (live && window.EventSource) {
      const topic = live.dataset.live;
      let timer = null;
      const editing = function () {
        const field = document.activeElement;
        return field !== null && live.contains(field) &&
          field.matches("select, textarea, input:not([type=checkbox]):not([type=radio])");
      };
      const refresh = function () {
        timer = null;
        if (live.querySelector("details[open]") || editing()) {
          timer = setTimeout(refresh, 2000);
          return;
        }
        fetch(window.location.href, { credentials: "same-origin" })
          .then(function (response) {
            return response.ok ? response.text() : null;
          })
          .then(function (html) {
            if (!html) {
              return;
            }
            const next = new DOMParser()
              .parseFromString(html, "text/html")
              .querySelector('[data-live="' + topic + '"]');
            if (next) {
              live.innerHTML = next.innerHTML;
              if (live.dataset.liveEvery !== next.dataset.liveEvery) {
                if (next.dataset.liveEvery) {
                  live.dataset.liveEvery = next.dataset.liveEvery;
                } else {
                  delete live.dataset.liveEvery;
                }
                tick();
              }
            }
          })
          .catch(function () {});
      };
      listen([topic, "all"], function () {
        if (timer === null) {
          timer = setTimeout(refresh, 500);
        }
      });
      let ticker = null;
      const tick = function () {
        clearInterval(ticker);
        ticker = null;
        const every = Number(live.dataset.liveEvery || 0);
        if (every > 0) {
          ticker = setInterval(function () {
            if (timer === null) {
              refresh();
            }
          }, every * 1000);
        }
      };
      tick();
    }

    // The sidebar's running commands (D219): fetched again from
    // /system/activity, at most every half second, when the queue
    // changes. Without script they are as of page load.
    const activity = document.querySelector("[data-sidebar-activity]");
    if (activity) {
      let pending = null;
      const reload = function () {
        pending = null;
        fetch(base + "/system/activity", { credentials: "same-origin" })
          .then(function (response) {
            return response.ok ? response.text() : null;
          })
          .then(function (html) {
            if (!html) {
              return;
            }
            const next = new DOMParser()
              .parseFromString(html, "text/html")
              .querySelector("[data-sidebar-activity]");
            if (next) {
              activity.innerHTML = next.innerHTML;
              activity.hidden = next.hidden;
            }
          })
          .catch(function () {});
      };
      listen(["commands", "all"], function () {
        if (pending === null) {
          pending = setTimeout(reload, 500);
        }
      });
    }

    // The header search filters the series index (any view) as you type;
    // submitting still works without script.
    const search = document.querySelector(".series-search input");
    const list = document.querySelector("[data-series-list]");
    if (search && list) {
      search.addEventListener("input", function () {
        const term = search.value.trim().toLowerCase();
        for (const item of list.querySelectorAll("[data-title]")) {
          item.hidden = term !== "" && !item.dataset.title.includes(term);
        }
      });
    }

    // Interactive search (D220) and Cleanup (D223): the page opens at
    // once and its results area fetches what takes many seconds
    // (`?results=1`, `?list=1`); without script the area links to the
    // page with its results instead. The toolbar's count is the
    // fragment's `data-count`, else its rows.
    const searchResults = document.querySelector("[data-search-results]");
    if (searchResults) {
      const failed = function () {
        const alert = document.createElement("div");
        alert.className = "alert danger";
        alert.setAttribute("role", "alert");
        alert.textContent =
          searchResults.dataset.failed || "The search failed; reload to try again";
        searchResults.replaceChildren(alert);
        searchResults.removeAttribute("aria-busy");
      };
      fetch(searchResults.dataset.searchResults, { credentials: "same-origin" })
        .then(function (response) {
          // A redirect is the sign-in page, not results.
          return response.ok && !response.redirected ? response.text() : null;
        })
        .then(function (html) {
          if (html === null) {
            failed();
            return;
          }
          searchResults.innerHTML = html;
          searchResults.removeAttribute("aria-busy");
          const count = document.querySelector("[data-search-count]");
          if (count) {
            const counted = searchResults.querySelector("[data-count]");
            count.textContent = counted
              ? counted.dataset.count
              : String(searchResults.querySelectorAll("tbody tr").length);
            count.hidden = false;
          }
        })
        .catch(failed);
    }

    // Unsaved changes (D191; Sonarr #6102): an edit form (one with a
    // Save bar) that was changed asks before the page is left; saving
    // or submitting it doesn't.
    const unsaved = new Set();
    for (const form of document.querySelectorAll("form")) {
      if (form.method.toLowerCase() !== "post" || !form.querySelector(".form-actions")) {
        continue;
      }
      const mark = function () {
        unsaved.add(form);
      };
      form.addEventListener("input", mark);
      form.addEventListener("change", mark);
      form.addEventListener("submit", function () {
        unsaved.clear();
      });
    }
    window.addEventListener("beforeunload", function (event) {
      if (unsaved.size > 0) {
        event.preventDefault();
        event.returnValue = "";
      }
    });
  });
})();
