// Denkeeper web UI: the few things plain HTML can't do (D5, D29).
"use strict";

(function () {
  document.addEventListener("DOMContentLoaded", function () {
    // The small screens' drawer: the button says whether it is open, and
    // the scrim behind it or Escape closes it.
    const sidebarButton = document.getElementById("sidebar-toggle");
    const scrim = document.getElementById("sidebar-scrim");
    const setSidebar = function (open) {
      document.body.classList.toggle("sidebar-open", open);
      if (sidebarButton) {
        sidebarButton.setAttribute("aria-expanded", open ? "true" : "false");
      }
      if (scrim) {
        scrim.hidden = !open;
      }
    };
    if (sidebarButton) {
      sidebarButton.addEventListener("click", function () {
        setSidebar(!document.body.classList.contains("sidebar-open"));
      });
    }
    if (scrim) {
      scrim.addEventListener("click", function () {
        setSidebar(false);
      });
    }
    document.addEventListener("keydown", function (event) {
      if (event.key === "Escape" && document.body.classList.contains("sidebar-open")) {
        setSidebar(false);
        if (sidebarButton) {
          sidebarButton.focus();
        }
      }
    });

    // One stream of /events per page, opened only when something on the
    // page listens to it, and closed while the page is hidden or left:
    // over HTTP/1.1 a browser keeps about six connections to a server,
    // and a stream in every open tab would leave the pages' fetches
    // waiting. Back in view it opens again and every listener runs once,
    // for what it missed.
    const base = document.body.dataset.base || "";
    let stream = null;
    const listeners = [];
    const attach = function (listener) {
      for (const name of listener.names) {
        stream.addEventListener(name, listener.handler);
      }
    };
    const open = function () {
      if (stream !== null || listeners.length === 0 || document.hidden) {
        return false;
      }
      stream = new EventSource(base + "/events");
      for (const listener of listeners) {
        attach(listener);
      }
      return true;
    };
    const close = function () {
      if (stream !== null) {
        stream.close();
        stream = null;
      }
    };
    const reopen = function () {
      if (open()) {
        for (const listener of listeners) {
          listener.handler();
        }
      }
    };
    const listen = function (names, handler) {
      if (!window.EventSource) {
        return;
      }
      const listener = { names: names, handler: handler };
      listeners.push(listener);
      if (stream === null) {
        open();
      } else {
        attach(listener);
      }
    };
    document.addEventListener("visibilitychange", function () {
      if (document.hidden) {
        close();
      } else {
        reopen();
      }
    });
    window.addEventListener("pagehide", close);
    window.addEventListener("pageshow", function (event) {
      // Back from the browser's page cache, which pagehide closed it for.
      if (event.persisted) {
        reopen();
      }
    });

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
    // /system/activity when the queue changes, at most once a second:
    // every command's change of status announces it, housekeeping's too,
    // which the block leaves out, and the event doesn't say whose.
    // Without script they are as of page load.
    const activity = document.querySelector("[data-sidebar-activity]");
    if (activity) {
      let pending = null;
      let fetched = 0;
      const reload = function () {
        pending = null;
        fetched = Date.now();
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
          pending = setTimeout(reload, Math.max(500, fetched + 1000 - Date.now()));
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
